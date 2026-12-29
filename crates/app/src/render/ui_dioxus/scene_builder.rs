//! UI scene building and window resize handling.

use bevy::prelude::*;
use bevy::render::render_resource::Extent3d;
use pentimento_dioxus_ui::UiEvent;
use pentimento_scene::OutboundUiMessages;

use super::event_bridge::{BlitzDocumentResource, DioxusEventReceiver};
use super::resources::{DioxusRenderTarget, DioxusSetupStatus, DioxusUiState, VelloSceneBuffer};

/// Build the UI scene from BlitzDocument (runs every frame in main world).
/// This is an exclusive system because BlitzDocumentResource is NonSend.
pub fn build_ui_scene(world: &mut World) {
    // Skip if setup hasn't completed yet (receiver doesn't exist until then)
    {
        let status = world.resource::<DioxusSetupStatus>();
        if !status.setup_done {
            return;
        }
    }

    // Process network and document messages first (asset loading, head elements)
    // This ensures resources are loaded before the UI tries to use them
    {
        if let Some(mut doc_resource) = world.get_non_send_mut::<BlitzDocumentResource>() {
            doc_resource.document.process_messages();
        }
    }

    // Drain queued input events from the channel receiver
    let events: Vec<UiEvent> = {
        if let Some(receiver) = world.get_non_send::<DioxusEventReceiver>() {
            receiver.0.try_iter().collect()
        } else {
            // This shouldn't happen since we check setup_done above
            Vec::new()
        }
    };

    // Process input events and poll the document (needs mutable access, separate scope)
    let viewport_clicked = {
        let Some(mut doc_resource) = world.get_non_send_mut::<BlitzDocumentResource>() else {
            return;
        };

        // Always poll to process any pending state changes from IPC messages.
        // This is critical: IPC messages (like ShowAddObjectMenu) update shared state,
        // and the component needs to poll to read that state and update its signals.
        // Without this, state changes from handle_ui_to_bevy_messages wouldn't be reflected.
        doc_resource.document.poll();

        // Forward queued events to BlitzDocument
        for event in &events {
            doc_resource.document.handle_event(event.clone());
        }

        // Don't call force_render() here - poll() already handles reactive updates.
        // force_render() uses rebuild() which APPENDS nodes, causing UI duplication.
        // Signal changes in event handlers automatically mark scopes dirty for poll().

        // Check if a viewport click occurred (click outside UI elements)
        doc_resource.document.take_viewport_clicked()
    };

    // If viewport was clicked, notify UI to close menus
    if viewport_clicked {
        if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
            outbound.send(pentimento_ipc::BevyToUi::CloseMenus);
        }
    }

    world.resource_scope(|world, mut buffer: Mut<VelloSceneBuffer>| {
        if let Some(resource) = world.get_non_send::<BlitzDocumentResource>() {
            resource.document.paint_to_scene(&mut buffer.scene);
        }
    });
}

/// Handle window resize - update texture, UI state, and BlitzDocument.
/// This is an exclusive system because BlitzDocumentResource is NonSend.
pub fn handle_window_resize(world: &mut World) {
    let mut query = world.query_filtered::<&Window, Changed<Window>>();
    let Some(window) = query.iter(world).next() else {
        return;
    };
    let viewport = DioxusUiState::from(window);
    let DioxusUiState {
        width,
        height,
        scale,
    } = viewport;
    if width == 0 || height == 0 || world.get_resource::<DioxusUiState>() == Some(&viewport) {
        return;
    }
    let Some(mut doc) = world.get_non_send_mut::<BlitzDocumentResource>() else {
        return;
    };
    doc.document.set_viewport(width, height, f64::from(scale));
    world.insert_resource(viewport);

    // Resize the Bevy Image asset
    let handle = world
        .get_resource::<DioxusRenderTarget>()
        .map(|rt| rt.handle.clone());
    if let Some(handle) = handle {
        if let Some(mut images) = world.get_resource_mut::<Assets<Image>>() {
            if let Some(mut image) = images.get_mut(&handle) {
                image.resize(Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                });
            }
        }
    }
}
