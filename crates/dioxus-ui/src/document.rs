//! Blitz Document Integration for Dioxus UI
//!
//! This module provides the integration between Dioxus components and Blitz's
//! rendering pipeline, enabling CSS/layout-aware rendering to Vello.
//!
//! # Architecture
//!
//! 1. `DioxusDocument` wraps a Dioxus VirtualDom with a Blitz BaseDocument
//! 2. `poll()` processes VirtualDom changes and updates the DOM tree
//! 3. `resolve()` computes CSS styles and Taffy layout
//! 4. `paint_to_scene()` renders to a Vello Scene via anyrender
//!
//! # Providers (matching official Dioxus Bevy example)
//!
//! - `BevyNetProvider`: Handles asset loading (CSS, images, fonts)
//! - `DioxusDocumentProxy`: Handles head elements (Title, Meta, Style, etc.)

use std::rc::Rc;

use anyrender_vello::VelloScenePainter;
use blitz_dom::{Document, DocumentConfig, NodeId};
use blitz_traits::shell::{ColorScheme, Viewport};
use crossbeam_channel::Receiver;
use dioxus::prelude::*;
use dioxus_native_dom::DioxusDocument;
use pentimento_ipc::{LayoutInfo, LayoutRegion, UiToBevy};
use tracing::{debug, info};
use vello::Scene;

use crate::PentimentoApp;
use crate::bridge::DioxusBridge;
use crate::components::PressedBox;

/// Logical viewport for custom controls using window-relative pointer positions.
#[derive(Clone)]
pub(crate) struct WindowSize(pub Rc<std::cell::Cell<[f32; 2]>>);
use crate::document_proxy::{DioxusDocumentProxy, DocumentMessage};
use crate::net_provider::BevyNetProvider;

/// Wrapper around DioxusDocument that provides Vello rendering integration.
///
/// This struct manages the lifecycle of a Dioxus UI document:
/// - Creates the document from the PentimentoApp component
/// - Handles updates via poll()
/// - Paints to a Vello Scene using blitz-paint
///
/// Includes provider integration for:
/// - Asset loading via `BevyNetProvider`
/// - Head element handling via `DioxusDocumentProxy`
pub struct BlitzDocument {
    doc: DioxusDocument,
    width: u32,
    height: u32,
    scale: f64,
    doc_receiver: Receiver<DocumentMessage>,
    /// Set when a pointer release misses the controls.
    viewport_clicked: bool,
    bridge: DioxusBridge,
    last_layout: Option<LayoutInfo>,
    keyboard_capture: bool,
    initial_focus: Option<NodeId>,
    pressed: PressedBox,
    window: WindowSize,
}

fn logical_size(width: u32, height: u32, scale: f64) -> [f32; 2] {
    [width as f32 / scale as f32, height as f32 / scale as f32]
}

impl BlitzDocument {
    /// Create a new BlitzDocument with the PentimentoApp component.
    ///
    /// # Arguments
    /// * `width` - Viewport width in physical pixels
    /// * `height` - Viewport height in physical pixels
    /// * `scale` - Physical pixels per CSS pixel
    /// * `bridge` - The IPC bridge for communication with Bevy
    pub fn new(width: u32, height: u32, scale: f64, bridge: DioxusBridge) -> Self {
        info!("BlitzDocument::new({}x{}, scale={})", width, height, scale);

        // Create channel for document proxy communication
        let (doc_sender, doc_receiver) = crossbeam_channel::unbounded();

        // Create the Dioxus VirtualDom with our app component
        let vdom = VirtualDom::new_with_props(
            PentimentoApp,
            crate::app::PentimentoAppProps {
                bridge: bridge.clone(),
            },
        );

        // Configure the document with viewport settings
        let config = DocumentConfig {
            viewport: Some(Viewport::new(
                width,
                height,
                scale as f32,
                ColorScheme::Dark,
            )),
            ..Default::default()
        };

        // Create the DioxusDocument which wraps VirtualDom + BaseDocument
        let mut doc = DioxusDocument::new(vdom, config);

        // Set up NetProvider for asset loading (CSS, images, fonts)
        // The new blitz API handles resource loading internally via the NetHandler
        let net_provider = BevyNetProvider::shared();
        doc.inner.borrow_mut().set_net_provider(net_provider);
        info!("BevyNetProvider configured for asset loading");

        // Set up DocumentProxy for head elements (Title, Meta, Style, etc.)
        let pressed = PressedBox::default();
        let for_events = pressed.clone();
        let window = WindowSize(Rc::new(std::cell::Cell::new(logical_size(
            width, height, scale,
        ))));
        let dimensions = window.clone();
        let proxy = Rc::new(DioxusDocumentProxy::new(doc_sender));
        doc.vdom.in_scope(dioxus_core::ScopeId::ROOT, move || {
            dioxus::prelude::provide_context(for_events);
            dioxus::prelude::provide_context(dimensions);
            dioxus::prelude::provide_context(proxy as Rc<dyn dioxus::document::Document>);
        });
        info!("DioxusDocumentProxy configured for head elements");

        // Initial build: build the Dioxus component tree into the DOM
        doc.initial_build();

        // Resolve styles and layout
        doc.inner.borrow_mut().resolve(bridge.elapsed());

        Self::focus_editor_if_blurred(&mut doc.inner.borrow_mut());

        Self {
            doc,
            width,
            height,
            scale,
            doc_receiver,
            viewport_clicked: false,
            bridge,
            last_layout: None,
            keyboard_capture: false,
            initial_focus: None,
            pressed,
            window,
        }
    }

    /// Update the viewport size.
    ///
    /// Call this when the window is resized.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.set_viewport(width, height, self.scale);
    }

    /// Resize the physical texture and keep pointer geometry in CSS pixels.
    /// A monitor change can alter scale without changing physical dimensions.
    pub fn set_viewport(&mut self, width: u32, height: u32, scale: f64) {
        if width == self.width && height == self.height && scale == self.scale {
            return;
        }
        if width == 0 || height == 0 || !scale.is_finite() || scale <= 0. {
            return;
        }

        debug!("BlitzDocument resize: {}x{}", width, height);
        self.width = width;
        self.height = height;
        self.scale = scale;
        self.window.0.set(logical_size(width, height, scale));
        self.doc.vdom.mark_dirty(dioxus_core::ScopeId::APP);

        // Update the viewport in the document
        self.doc.inner.borrow_mut().set_viewport(Viewport::new(
            width,
            height,
            self.scale as f32,
            ColorScheme::Dark,
        ));

        // Re-resolve layout with new dimensions
        self.doc.inner.borrow_mut().resolve(self.bridge.elapsed());
    }

    /// Process pending VirtualDom updates and re-resolve layout.
    ///
    /// Call this each frame to process any Dioxus state changes.
    /// Returns true if any changes were processed.
    pub fn poll(&mut self) -> bool {
        // Poll returns true if there were pending updates
        if self.bridge.read().expire_notice(std::time::Instant::now()) {
            self.doc.vdom.mark_dirty(dioxus_core::ScopeId::APP);
        }
        let had_updates = self.doc.poll(None);
        debug!("poll: doc.poll() returned {}", had_updates);

        // A CSS transition can outlive the DOM diff that started it. Keep
        // advancing Blitz's clock even when no new IPC message arrives.
        self.doc.inner.borrow_mut().resolve(self.bridge.elapsed());

        self.update_input_regions();
        had_updates
    }

    /// Report the actual layout in logical window coordinates, including
    /// full-size modal backdrops. Only changes cross the bridge.
    fn update_input_regions(&mut self) {
        let mut doc = self.doc.inner.borrow_mut();
        let initial = doc.query_selector(".focus-on-open").ok().flatten();
        if self.initial_focus != initial {
            self.initial_focus = initial;
            if let Some(id) = initial.or_else(|| doc.query_selector(".app-root").ok().flatten()) {
                doc.set_focus_to(id);
            }
        }
        // Graph shortcuts belong to the focused canvas or one of its
        // controls. The scene otherwise handles the same keys.
        let focused = doc.get_focussed_node_id();
        let keyboard = initial.is_some()
            || std::iter::successors(focused, |id| doc.get_node(*id)?.parent)
                .filter_map(|id| doc.get_node(id)?.element_data())
                .any(|el| {
                    matches!(el.name.local.as_ref(), "input" | "textarea" | "select")
                        || el
                            .attr(blitz_dom::local_name!("class"))
                            .is_some_and(|class| {
                                class.split_whitespace().any(|c| c == "graph-pane")
                            })
                });
        if keyboard != self.keyboard_capture {
            self.keyboard_capture = keyboard;
            self.bridge.send(UiToBevy::SetUiInputCapture { keyboard });
        }
        let areas = ".panel, .dropdown, .toolbar-menu-backdrop, .add-menu-backdrop, .file-backdrop, .dialog-backdrop";
        let mut layout = LayoutInfo::default();
        for id in doc
            .query_selector_all(areas)
            .expect("static UI region selector")
        {
            let Some(rect) = doc.get_client_bounding_rect(id) else {
                continue;
            };
            if rect.width <= 0.0 || rect.height <= 0.0 {
                continue;
            }
            layout.regions.push(LayoutRegion {
                id: format!("{id:?}"),
                x: rect.x as f32,
                y: rect.y as f32,
                width: rect.width as f32,
                height: rect.height as f32,
                z_index: layout.regions.len() as i32,
                accepts_keyboard: keyboard,
            });
        }
        if self.last_layout.as_ref() != Some(&layout) {
            self.last_layout = Some(layout.clone());
            self.bridge.send(UiToBevy::LayoutUpdate(layout));
        }
    }

    /// Redraw the component that reads the shared state. Dioxus puts the
    /// error and suspense boundaries in the root scope above the application.
    pub fn mark_dirty_and_poll(&mut self) {
        self.doc.vdom.mark_dirty(dioxus_core::ScopeId::APP);
        self.poll();
    }

    /// Retained for callers of the original document adapter. Rebuilding a
    /// mounted DOM would duplicate the controls and lose text focus.
    pub fn force_render(&mut self) {
        self.mark_dirty_and_poll();
    }

    /// Process pending document messages from the DocumentProxy.
    ///
    /// This should be called each frame to process head element requests.
    /// Note: Network resources are handled internally by the blitz NetHandler.
    pub fn process_messages(&mut self) {
        let mut had_messages = false;

        // Handle head element creation (Title, Meta, Style, etc.)
        while let Ok(msg) = self.doc_receiver.try_recv() {
            match msg {
                DocumentMessage::CreateHeadElement(el) => {
                    debug!("Creating head element: <{}>", el.name);
                    self.doc
                        .create_head_element(&el.name, &el.attributes, &el.contents);
                    had_messages = true;
                }
            }
        }

        // If we processed messages, we need to re-poll and re-resolve
        if had_messages {
            debug!("Processed provider messages, re-resolving layout");
            self.doc.inner.borrow_mut().resolve(self.bridge.elapsed());
        }
    }

    /// Paint the document to a Vello Scene.
    ///
    /// This uses blitz-paint to convert the DOM tree to anyrender draw commands,
    /// which are then converted to Vello draw commands via VelloScenePainter.
    pub fn paint_to_scene(&self, scene: &mut Scene) {
        // Reset the scene before painting
        scene.reset();

        // Create a VelloScenePainter which implements anyrender::PaintScene
        let mut painter = VelloScenePainter::new(scene);

        // Paint the document using blitz-paint
        // This converts the styled/laid-out DOM tree to draw commands
        blitz_paint::paint_scene(
            &mut painter,
            &mut self.doc.inner.borrow_mut(),
            self.scale,
            self.width,
            self.height,
            0, // x_offset
            0, // y_offset
        );
    }

    /// Get the current viewport dimensions.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Get access to the underlying DioxusDocument for event handling.
    pub fn document(&mut self) -> &mut DioxusDocument {
        &mut self.doc
    }

    /// Check and clear the viewport clicked flag.
    /// Returns true if a click occurred outside UI elements since last check.
    pub fn take_viewport_clicked(&mut self) -> bool {
        std::mem::take(&mut self.viewport_clicked)
    }

    /// Use the same hit test as event dispatch. Text and comment nodes do
    /// not necessarily have a layout box of their own.
    pub fn handle_event(&mut self, event: blitz_traits::events::UiEvent) {
        if matches!(event, blitz_traits::events::UiEvent::KeyDown(_)) {
            Self::focus_editor_if_blurred(&mut self.doc.inner.borrow_mut());
        }
        if let blitz_traits::events::UiEvent::PointerDown(e) = &event {
            let doc = self.doc.inner.borrow();
            let bounds = doc
                .hit(e.coords.page_x, e.coords.page_y)
                .and_then(|hit| doc.get_client_bounding_rect(hit.node_id))
                .map(|rect| crate::components::pointer::Bounds {
                    left: rect.x,
                    top: rect.y,
                    width: rect.width,
                    height: rect.height,
                });
            self.pressed.0.set(bounds);
        }
        if let blitz_traits::events::UiEvent::PointerUp(e) = &event {
            let doc = self.doc.inner.borrow();
            self.viewport_clicked |= doc.hit(e.coords.page_x, e.coords.page_y).is_none_or(|hit| {
                doc.get_node(hit.node_id)
                    .and_then(|node| node.element_data())
                    .and_then(|element| element.attr(blitz_dom::local_name!("class")))
                    .is_some_and(|class| {
                        class
                            .split_whitespace()
                            .any(|word| word == "keyboard-focus-trap")
                    })
            });
        }
        self.doc.handle_ui_event(event);
    }

    /// Blitz can clear focus after clicking a button. It then targets
    /// <html>, outside the editor's key handler. Restore its entry point
    /// without moving focus away from text, graph or dialog controls.
    fn focus_editor_if_blurred(doc: &mut blitz_dom::BaseDocument) {
        if doc.get_focussed_node_id() == Some(doc.root_element().id)
            && let Some(id) = doc
                .query_selector(".app-root")
                .expect("static editor selector")
        {
            doc.set_focus_to(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlitzKey, BlitzKeyCode, BlitzKeyEvent, BlitzKeyLocation, BlitzModifiers, KeyState, UiEvent,
    };
    use pentimento_ipc::{BevyToUi, ProjectCommand};

    fn key(doc: &mut BlitzDocument, key: BlitzKey, code: BlitzKeyCode, modifiers: BlitzModifiers) {
        doc.handle_event(UiEvent::KeyDown(BlitzKeyEvent {
            key,
            code,
            modifiers,
            location: BlitzKeyLocation::Standard,
            text: None,
            state: KeyState::Pressed,
            is_auto_repeating: false,
            is_composing: false,
        }));
        doc.poll();
    }

    #[test]
    fn changing_monitor_scale_keeps_input_and_layout_in_css_pixels() {
        let (bridge, _handle) = DioxusBridge::new();
        let mut doc = BlitzDocument::new(1920, 1080, 1.5, bridge);
        for (physical, scale, logical) in [
            ((1920, 1080), 1.5, [1280., 720.]),
            ((1920, 1080), 1., [1920., 1080.]),
            ((2560, 1440), 2., [1280., 720.]),
        ] {
            doc.set_viewport(physical.0, physical.1, scale);
            doc.mark_dirty_and_poll();
            assert_eq!(doc.window.0.get(), logical);
            assert_eq!(doc.dimensions(), physical);
            assert!(
                doc.last_layout
                    .as_ref()
                    .unwrap()
                    .regions
                    .iter()
                    .any(|region| region.width == logical[0] && region.height == 48.)
            );
        }
    }

    #[test]
    fn an_external_receipt_closes_the_mounted_dialog_and_returns_shortcuts() {
        let (bridge, handle) = DioxusBridge::new();
        let mut doc = BlitzDocument::new(1280, 720, 1.0, bridge);
        doc.process_messages();
        handle.send(BevyToUi::ProjectStateChanged {
            generation: "4".into(),
            path: Some("/tmp/drawing.pentimento".into()),
            available: true,
            active: false,
            blocked: false,
            notice: None,
        });
        doc.mark_dirty_and_poll();
        let panels = doc.last_layout.as_ref().unwrap();
        assert!(
            panels
                .regions
                .iter()
                .any(|area| area.width == 1280.0 && area.height == 48.0)
        );
        let dialog = |doc: &BlitzDocument| {
            doc.doc
                .inner
                .borrow()
                .query_selector(".file-prompt")
                .unwrap()
                .is_some()
        };
        key(
            &mut doc,
            BlitzKey::Character("o".into()),
            BlitzKeyCode::KeyO,
            BlitzModifiers::CONTROL,
        );
        assert!(dialog(&doc) && doc.keyboard_capture);
        key(
            &mut doc,
            BlitzKey::Enter,
            BlitzKeyCode::Enter,
            BlitzModifiers::empty(),
        );
        let commands = || std::iter::from_fn(|| handle.try_recv());
        assert!(commands().any(|c| matches!(c, UiToBevy::ProjectCommand(ProjectCommand::Open { path }) if path == "/tmp/drawing.pentimento")));
        handle.send(BevyToUi::ProjectOperationFinished {
            operation: "Open".into(),
            success: true,
            message: "Opened".into(),
        });
        doc.mark_dirty_and_poll();
        doc.poll();
        assert!(!dialog(&doc) && !doc.keyboard_capture);
        key(
            &mut doc,
            BlitzKey::Character("s".into()),
            BlitzKeyCode::KeyS,
            BlitzModifiers::CONTROL,
        );
        assert!(
            commands().any(|c| matches!(c, UiToBevy::ProjectCommand(ProjectCommand::Save { .. })))
        );
    }

    #[test]
    fn dismissing_project_feedback_keeps_dock_positions_and_receipts() {
        let (bridge, handle) = DioxusBridge::new();
        let mut doc = BlitzDocument::new(1280, 720, 1., bridge.clone());
        doc.process_messages();
        doc.mark_dirty_and_poll();
        let dock = |doc: &BlitzDocument| {
            let dom = doc.doc.inner.borrow();
            let child = dom
                .query_selector(".object-dock > :first-child")
                .unwrap()
                .unwrap();
            let rect = dom.get_client_bounding_rect(child).unwrap();
            (rect.x, rect.y)
        };
        let before = dock(&doc);
        handle.send(BevyToUi::ProjectOperationFinished {
            operation: "Save".into(),
            success: true,
            message: "The project has been saved. Undo history is local to this session.".into(),
        });
        doc.mark_dirty_and_poll();
        assert_eq!(dock(&doc), before);
        click(&mut doc, "Dismiss project notice");
        assert!(bridge.read().project_notice().is_none());
        assert!(bridge.read().project_receipt.as_ref().unwrap().success);
        assert_eq!(dock(&doc), before);
        handle.send(BevyToUi::Error {
            code: "project".into(),
            message: "Choose another path".into(),
        });
        doc.mark_dirty_and_poll();
        click(&mut doc, "Dismiss error");
        assert!(bridge.read().error.is_none());
        assert_eq!(dock(&doc), before);
    }

    /// Use actual layout and event dispatch, including nested labels and SVG.
    fn click(doc: &mut BlitzDocument, label: &str) {
        use crate::{
            BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, PointerCoords,
            PointerDetails,
        };
        let rect = {
            let dom = doc.doc.inner.borrow();
            let node = dom
                .query_selector_all("button")
                .unwrap()
                .into_iter()
                .find(|&node| {
                    dom.get_node(node)
                        .and_then(|node| node.element_data())
                        .and_then(|element| element.attr(blitz_dom::local_name!("aria-label")))
                        == Some(label)
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            assert!(
                !dom.get_node(node)
                    .unwrap()
                    .outer_html()
                    .contains("disabled="),
                "{label} should be enabled"
            );
            dom.get_client_bounding_rect(node).unwrap()
        };
        let x = (rect.x + rect.width / 2.) as f32;
        let y = (rect.y + rect.height / 2.) as f32;
        let pointer = |down| BlitzPointerEvent {
            id: BlitzPointerId::Mouse,
            is_primary: true,
            coords: PointerCoords {
                page_x: x,
                page_y: y,
                screen_x: x,
                screen_y: y,
                client_x: x,
                client_y: y,
            },
            button: MouseEventButton::Main,
            buttons: if down {
                MouseEventButtons::from(MouseEventButton::Main)
            } else {
                MouseEventButtons::empty()
            },
            mods: BlitzModifiers::empty(),
            details: PointerDetails::default(),
            element: Default::default(),
            active_pointers: Default::default(),
        };
        doc.handle_event(UiEvent::PointerMove(pointer(false)));
        doc.handle_event(UiEvent::PointerDown(pointer(true)));
        doc.handle_event(UiEvent::PointerUp(pointer(false)));
        doc.poll();
    }

    #[test]
    fn depth_button_tracks_replies_and_keeps_file_shortcuts() {
        let (bridge, handle) = DioxusBridge::new();
        let mut doc = BlitzDocument::new(1920, 1080, 1., bridge);
        doc.process_messages();
        handle.send(BevyToUi::ProjectStateChanged {
            generation: "1".into(),
            path: None,
            available: true,
            active: false,
            blocked: false,
            notice: None,
        });
        for (enabled, press) in [(false, true), (true, true), (false, false)] {
            handle.send(BevyToUi::DepthViewState {
                available: true,
                enabled,
                reason: None,
            });
            doc.mark_dirty_and_poll();
            let dom = doc.doc.inner.borrow();
            let selected = dom
                .query_selector(".tool-button-selected")
                .unwrap()
                .is_some();
            assert_eq!(selected, enabled);
            drop(dom);
            if !press {
                break;
            }
            click(&mut doc, "Toggle depth view");
            let command = std::iter::from_fn(|| handle.try_recv())
                .find(|command| matches!(command, UiToBevy::SetDepthView { .. }));
            assert!(
                matches!(command, Some(UiToBevy::SetDepthView { enabled: to }) if to != enabled)
            );
        }
        let decimal = |doc: &mut BlitzDocument| {
            key(
                doc,
                BlitzKey::Character(".".into()),
                BlitzKeyCode::Period,
                BlitzModifiers::empty(),
            )
        };
        let frames = || {
            std::iter::from_fn(|| handle.try_recv())
                .filter(|msg| {
                    matches!(
                        msg,
                        UiToBevy::CameraCommand(pentimento_ipc::CameraCommand::Frame)
                    )
                })
                .count()
        };
        decimal(&mut doc);
        assert_eq!(frames(), 1);
        key(
            &mut doc,
            BlitzKey::Character("o".into()),
            BlitzKeyCode::KeyO,
            BlitzModifiers::CONTROL,
        );
        assert!(doc.keyboard_capture);
        decimal(&mut doc);
        assert_eq!(frames(), 0);
        assert!(
            doc.doc
                .inner
                .borrow()
                .query_selector(".file-prompt")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn live_reduction_follows_its_settings_until_the_engine_applies_it() {
        use pentimento_ipc::{
            EditMode, SculptAlpha, SculptBrushSettings, SculptCommand, SculptDetail, SculptFalloff,
            SculptMeshInfo, SculptPreviewCommand, SculptPreviewInfo, SculptPreviewStage,
            SculptRebuild, SculptShading, SculptTool,
        };
        let (bridge, handle) = DioxusBridge::new();
        let mut doc = BlitzDocument::new(1280, 1900, 1., bridge);
        handle.send(BevyToUi::EditModeChanged {
            mode: EditMode::Sculpt,
        });
        handle.send(BevyToUi::SculptBrushStateChanged {
            settings: Some(SculptBrushSettings {
                tool: SculptTool::Push,
                radius: 0.2,
                strength: 0.5,
                hardness: 0.5,
                autosmooth: 0.1,
                falloff: SculptFalloff::Smooth,
                spacing: 0.12,
                subtract: false,
                symmetry: [false; 3],
                stabilizer: 0.,
                front_faces_only: false,
                pressure_size: false,
                pressure_strength: true,
                alpha: SculptAlpha::None,
                detail: SculptDetail::default(),
                shading: SculptShading::Object,
                wireframe: false,
                painted_height: true,
            }),
        });
        let report = |doc: &mut BlitzDocument, stage: Option<SculptPreviewStage>| {
            let preview = stage.map(|stage| SculptPreviewInfo {
                stage,
                reduces: true,
                ..Default::default()
            });
            handle.send(BevyToUi::SculptMeshChanged {
                mesh: Some(SculptMeshInfo {
                    faces: 400,
                    quads: 200,
                    preview,
                    ..Default::default()
                }),
            });
            doc.mark_dirty_and_poll();
        };
        let changes = || {
            std::iter::from_fn(|| handle.try_recv())
                .filter_map(|c| match c {
                    UiToBevy::SculptCommand(SculptCommand::Preview { command }) => Some(command),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let reduction = |quads| SculptPreviewCommand::Show {
            rebuild: SculptRebuild::Reduce {
                ratio: 0.5,
                quads,
                deviation: None,
            },
        };
        report(&mut doc, None);
        click(&mut doc, "Live preview");
        assert_eq!(changes(), [reduction(true)]);
        report(&mut doc, Some(SculptPreviewStage::Ready));
        click(&mut doc, "Largest distance");
        assert!(changes().is_empty());
        click(&mut doc, "Triangles");
        doc.poll();
        assert_eq!(changes(), [reduction(false)]);
        report(&mut doc, Some(SculptPreviewStage::Applying));
        click(&mut doc, "Quads");
        assert!(changes().is_empty());
    }

    #[test]
    fn mounted_graph_tracks_the_selected_object_and_forwards_a_keyboard_edit() {
        use pentimento_frontend_core::material_graph::Catalog;
        use pentimento_ipc::{
            EditMode, LookCommand, LookState, ObjectMaterial, SelectedMaterial, SurfaceState,
        };
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/ui/fixtures/material-catalog.json"
        ))
        .unwrap();
        let catalog: Catalog = serde_json::from_value(fixture["catalog"].clone()).unwrap();
        let graph = catalog
            .surface_graph("GlowSurface", &Default::default())
            .unwrap();
        let (bridge, handle) = DioxusBridge::new();
        let mut doc = BlitzDocument::new(1280, 800, 1., bridge.clone());
        handle.send(BevyToUi::MaterialCatalog {
            catalog: fixture["catalog"].clone(),
            materials: vec![],
        });
        handle.send(BevyToUi::LookStateChanged(Box::new(LookState {
            lights: vec![],
            surroundings: Default::default(),
            panorama: None,
            ground: true,
            view: Default::default(),
            render: Default::default(),
            bounce: Default::default(),
            bounce_status: Default::default(),
            sky: Default::default(),
            ambient_occlusion: Default::default(),
            material: Some(SelectedMaterial {
                owner: Some("42".into()),
                name: "Vase".into(),
                material: ObjectMaterial {
                    color: [0.2; 3],
                    opacity: 1.,
                    metallic: 0.,
                    roughness: 0.3,
                    reflectance: 0.5,
                    emissive: [0.; 3],
                    emissive_strength: 0.,
                    clearcoat: 0.,
                    clearcoat_roughness: 0.4,
                    double_sided: false,
                    optics: Default::default(),
                },
                surface: Some(SurfaceState {
                    graph: serde_json::to_value(graph).unwrap(),
                    edit: 7,
                }),
            }),
            selected: 1,
            can_undo: true,
            can_redo: false,
            picking_focus: false,
            turntable: None,
            busy: false,
            light_patterns: true,
            cameras: Vec::new(),
            medium: None,
        })));
        bridge.read().surface.open();
        doc.mark_dirty_and_poll();
        let cards = |doc: &BlitzDocument| {
            doc.doc
                .inner
                .borrow()
                .query_selector_all(".graph-card")
                .unwrap()
                .len()
        };
        assert_eq!(cards(&doc), 2);
        let focus = |doc: &mut BlitzDocument| {
            let mut dom = doc.doc.inner.borrow_mut();
            let id = dom.query_selector(".graph-canvas").unwrap().unwrap();
            dom.set_focus_to(id);
        };
        focus(&mut doc);
        key(
            &mut doc,
            BlitzKey::Character("a".into()),
            BlitzKeyCode::KeyA,
            BlitzModifiers::CONTROL,
        );
        assert!(doc.keyboard_capture);
        key(
            &mut doc,
            BlitzKey::Character("d".into()),
            BlitzKeyCode::KeyD,
            BlitzModifiers::CONTROL,
        );
        doc.poll();
        let edit = std::iter::from_fn(|| handle.try_recv())
            .find_map(|c| match c {
                UiToBevy::LookCommand(LookCommand::SetSurface {
                    owner,
                    graph: Some(g),
                    edit,
                }) => Some((owner, g, edit)),
                _ => None,
            })
            .expect("duplicate the surface, keeping only one output");
        assert_eq!(edit.0.as_deref(), Some("42"));
        assert_eq!(edit.1["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(edit.2, 8);
        assert_eq!(cards(&doc), 3);
        handle.send(BevyToUi::EditModeChanged {
            mode: EditMode::Sculpt,
        });
        doc.mark_dirty_and_poll();
        assert_eq!(cards(&doc), 0);
        assert!(bridge.read().surface.shown().is_none());
        assert!(std::iter::from_fn(|| handle.try_recv()).any(|c| matches!(
            c,
            UiToBevy::LookCommand(LookCommand::ShowSurface { shown: false })
        )));
    }
}
