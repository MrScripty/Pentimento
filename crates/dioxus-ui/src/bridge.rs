//! IPC bridge between Dioxus UI and Bevy
//!
//! Uses Rust channels instead of console.log interception like CEF mode.

use pentimento_frontend_core::{NativeUiState, apply_native_ui_message};
use pentimento_ipc::{
    AddObjectRequest, AddPaintCanvasRequest, AmbientOcclusionSettings, BevyToUi, CameraCommand,
    DiffusionRequest, EditMode, LightingSettings, MaterialCommand, MeshEditCommand,
    MeshSelectionMode, ModelingCommand, ObjectCommand, PaintCommand, PrimitiveType, SculptCommand,
    UiToBevy,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

pub type SharedUiState = NativeUiState;

/// Bridge for sending messages from Dioxus UI to Bevy
#[derive(Clone)]
pub struct DioxusBridge {
    started: std::time::Instant,
    to_bevy: mpsc::Sender<UiToBevy>,
    from_bevy: Arc<Mutex<mpsc::Receiver<BevyToUi>>>,
    /// Flag indicating messages are pending from Bevy.
    /// Set by DioxusBridgeHandle when sending, cleared when messages are consumed.
    pending_messages: Arc<AtomicBool>,
    /// Shared UI state that can be updated from Bevy and read by the component.
    /// This ensures state persists and is available on any render.
    shared_state: Arc<Mutex<SharedUiState>>,
}

// Manual PartialEq implementation for Dioxus Props compatibility.
// Always returns false to opt out of Dioxus memoization, ensuring the component
// re-runs when force_render() is called to process external channel messages.
impl PartialEq for DioxusBridge {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

impl DioxusBridge {
    /// Create a new bridge pair
    pub fn new() -> (Self, DioxusBridgeHandle) {
        let (to_bevy_tx, to_bevy_rx) = mpsc::channel();
        let (from_bevy_tx, from_bevy_rx) = mpsc::channel();
        let pending_messages = Arc::new(AtomicBool::new(false));
        let shared_state = Arc::new(Mutex::new(SharedUiState::default()));

        let bridge = Self {
            started: std::time::Instant::now(),
            to_bevy: to_bevy_tx,
            from_bevy: Arc::new(Mutex::new(from_bevy_rx)),
            pending_messages: pending_messages.clone(),
            shared_state: shared_state.clone(),
        };

        let handle = DioxusBridgeHandle {
            to_ui: from_bevy_tx,
            from_ui: to_bevy_rx,
            pending_messages,
            shared_state,
        };

        // Channel delivery is buffered, so this is safe before the Bevy
        // command dispatcher starts and also covers a late-created UI.
        bridge.get_depth_view_state();
        (bridge, handle)
    }

    /// Check if there are pending messages from Bevy.
    /// This can be used to trigger a re-render when messages arrive.
    pub fn has_pending_messages(&self) -> bool {
        self.pending_messages.load(Ordering::Acquire)
    }

    /// Clear the pending messages flag.
    /// Call this after processing all messages.
    pub fn clear_pending(&self) {
        self.pending_messages.store(false, Ordering::Release);
    }

    /// For coalescing consecutive changes to a graph property into one undo.
    pub(crate) fn elapsed(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub(crate) fn read(&self) -> std::sync::MutexGuard<'_, SharedUiState> {
        self.shared_state.lock().unwrap()
    }

    /// Get the shared UI state.
    /// Returns a copy of the current state.
    pub fn get_shared_state(&self) -> SharedUiState {
        self.shared_state.lock().unwrap().clone()
    }

    /// Update the add menu visibility.
    /// This is called by the component to close the menu.
    pub fn set_add_menu_visible(&self, show: bool) {
        let mut state = self.shared_state.lock().unwrap();
        state.show_add_menu = show;
    }

    /// Open the add menu at a specific position.
    /// This is called by the component when Shift+A is pressed.
    pub fn open_add_menu_at(&self, position: (f32, f32)) {
        let mut state = self.shared_state.lock().unwrap();
        state.show_add_menu = true;
        state.add_menu_position = position;
    }

    /// Try to receive a message from Bevy (non-blocking)
    pub fn try_recv_from_bevy(&self) -> Option<BevyToUi> {
        let lock_result = self.from_bevy.lock();
        if lock_result.is_err() {
            tracing::warn!("try_recv_from_bevy: mutex lock failed!");
            return None;
        }
        let guard = lock_result.unwrap();
        guard.try_recv().ok()
    }

    /// Graph edits update the native preview immediately. Engine replies carry
    /// edit numbers so an old preview cannot replace a newer local edit.
    pub(crate) fn edit_graphs(&self, edit: impl FnOnce(&mut NativeUiState)) {
        edit(&mut self.shared_state.lock().unwrap());
        self.flush_graphs();
        dioxus::prelude::dioxus_core::needs_update_any(dioxus::prelude::ScopeId::APP);
    }

    pub(crate) fn flush_graphs(&self) {
        let mut state = self.shared_state.lock().unwrap();
        if state.edit_mode != EditMode::None {
            state.surface.close();
        }
        if state.live.editing().is_some()
            && (state.edit_mode != EditMode::Paint
                || (state.live.graph().is_some()
                    && state.live.catalog.is_some()
                    && pentimento_frontend_core::graph_editor::Open::layer(&state).is_none()))
        {
            state.live.close();
        }
        for command in state.live.take_commands() {
            self.paint(command);
        }
        for command in state.surface.take_commands() {
            self.send(UiToBevy::LookCommand(command));
        }
    }

    pub(crate) fn send(&self, msg: UiToBevy) {
        let _ = self.to_bevy.send(msg);
    }

    // ========================================================================
    // Camera commands
    // ========================================================================

    pub fn camera_reset(&self) {
        self.send(UiToBevy::CameraCommand(CameraCommand::Reset));
    }

    pub fn camera_frame(&self) {
        self.send(UiToBevy::CameraCommand(CameraCommand::Frame));
    }

    pub fn camera_orbit(&self, delta_x: f32, delta_y: f32) {
        self.send(UiToBevy::CameraCommand(CameraCommand::Orbit {
            delta_x,
            delta_y,
        }));
    }

    pub fn camera_pan(&self, delta_x: f32, delta_y: f32) {
        self.send(UiToBevy::CameraCommand(CameraCommand::Pan {
            delta_x,
            delta_y,
        }));
    }

    pub fn camera_zoom(&self, delta: f32) {
        self.send(UiToBevy::CameraCommand(CameraCommand::Zoom { delta }));
    }

    // ========================================================================
    // Object commands
    // ========================================================================

    pub fn select_objects(&self, ids: Vec<String>) {
        self.send(UiToBevy::ObjectCommand(ObjectCommand::Select { ids }));
    }

    pub fn delete_objects(&self, ids: Vec<String>) {
        self.send(UiToBevy::ObjectCommand(ObjectCommand::Delete { ids }));
    }

    pub fn duplicate_objects(&self, ids: Vec<String>) {
        self.send(UiToBevy::ObjectCommand(ObjectCommand::Duplicate { ids }));
    }

    // ========================================================================
    // Material commands
    // ========================================================================

    pub fn update_material_property(
        &self,
        material_id: String,
        property: String,
        value: serde_json::Value,
    ) {
        self.send(UiToBevy::MaterialCommand(MaterialCommand::UpdateProperty {
            material_id,
            property,
            value,
        }));
    }

    // ========================================================================
    // Diffusion commands
    // ========================================================================

    pub fn start_diffusion(&self, request: DiffusionRequest) {
        self.send(UiToBevy::StartDiffusion(request));
    }

    pub fn cancel_diffusion(&self, task_id: String) {
        self.send(UiToBevy::CancelDiffusion { task_id });
    }

    // ========================================================================
    // Settings commands
    // ========================================================================

    pub fn update_lighting(&self, settings: LightingSettings) {
        self.send(UiToBevy::UpdateLighting(settings));
    }

    pub fn update_ambient_occlusion(&self, settings: AmbientOcclusionSettings) {
        self.send(UiToBevy::UpdateAmbientOcclusion(settings));
    }

    pub fn get_depth_view_state(&self) {
        self.send(UiToBevy::GetDepthViewState);
    }

    /// Request depth view without changing backend-authoritative display state.
    pub fn set_depth_view(&self, enabled: bool) {
        if !self.shared_state.lock().unwrap().depth_view_available {
            return;
        }
        self.send(UiToBevy::SetDepthView { enabled });
    }

    // ========================================================================
    // Add object commands
    // ========================================================================

    pub fn add_object(
        &self,
        primitive_type: PrimitiveType,
        position: Option<[f32; 3]>,
        name: Option<String>,
    ) {
        self.send(UiToBevy::AddObject(AddObjectRequest {
            primitive_type,
            position,
            name,
        }));
    }

    // ========================================================================
    // Paint canvas commands
    // ========================================================================

    /// Add a paint canvas in front of the camera and enter paint mode
    pub fn add_paint_canvas(&self, width: Option<u32>, height: Option<u32>) {
        self.send(UiToBevy::AddPaintCanvas(AddPaintCanvasRequest {
            width,
            height,
        }));
    }

    // ========================================================================
    // Paint commands
    // ========================================================================

    /// Leave the current mode and enter another
    pub fn set_edit_mode(&self, mode: EditMode) {
        self.send(UiToBevy::SetEditMode { mode });
    }

    /// Ask for the current brush, history and mode state
    pub fn request_brush_state(&self) {
        self.send(UiToBevy::RequestBrushState);
    }

    /// Send a painting command
    pub fn paint(&self, command: PaintCommand) {
        self.send(UiToBevy::PaintCommand(command));
    }

    /// Send a sculpting command
    pub fn sculpt(&self, command: SculptCommand) {
        self.send(UiToBevy::SculptCommand(command));
    }

    /// Undo or redo in the mode being used
    pub fn undo(&self, mode: EditMode, redo: bool) {
        self.send(pentimento_frontend_core::editor::history_step(mode, redo));
    }

    // ========================================================================
    // Mesh edit commands
    // ========================================================================

    /// Set mesh edit selection mode (Vertex/Edge/Face)
    pub fn set_mesh_selection_mode(&self, mode: MeshSelectionMode) {
        self.send(UiToBevy::MeshEditCommand(
            MeshEditCommand::SetSelectionMode(mode),
        ));
    }

    /// Choose a tool or change the selection
    pub fn mesh_edit(&self, command: MeshEditCommand) {
        self.send(UiToBevy::MeshEditCommand(command));
    }

    /// Send a modeling command
    pub fn model(&self, command: ModelingCommand) {
        self.send(UiToBevy::Modeling(command));
    }

    // ========================================================================
    // UI dirty notification
    // ========================================================================

    pub fn mark_dirty(&self) {
        self.send(UiToBevy::UiDirty);
    }
}

/// Handle given to Bevy side for IPC
pub struct DioxusBridgeHandle {
    /// Send messages to the UI
    pub to_ui: mpsc::Sender<BevyToUi>,
    /// Receive messages from the UI
    pub from_ui: mpsc::Receiver<UiToBevy>,
    /// Shared flag to notify UI that messages are pending
    pending_messages: Arc<AtomicBool>,
    /// Shared UI state for immediate updates (bypasses channel for critical state)
    shared_state: Arc<Mutex<SharedUiState>>,
}

impl DioxusBridgeHandle {
    /// Try to receive a message from the UI (non-blocking)
    pub fn try_recv(&self) -> Option<UiToBevy> {
        self.from_ui.try_recv().ok()
    }

    /// Send a message to the UI and set the pending flag.
    /// For certain messages, also updates shared state directly.
    pub fn send(&self, msg: BevyToUi) {
        // Update shared state directly for certain messages
        {
            let mut state = self.shared_state.lock().unwrap();
            apply_native_ui_message(&mut state, &msg);
        }

        match self.to_ui.send(msg) {
            Ok(()) => {
                // Set pending flag so component knows to check for messages
                self.pending_messages.store(true, Ordering::Release);
            }
            Err(e) => tracing::error!("DioxusBridgeHandle::send() failed: {:?}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolbar_follows_reported_material_progress_and_frame_timing() {
        let (bridge, handle) = DioxusBridge::new();
        handle.send(BevyToUi::MaterialProgress { done: 3, total: 29 });
        handle.send(BevyToUi::RenderStats {
            fps: 60.,
            frame_time_ms: 16.7,
            draw_calls: 42,
            triangles: 100,
        });
        assert_eq!(bridge.read().materials, [3, 29]);
        assert_eq!(bridge.read().render_stats, Some([60., 16.7]));
        handle.send(BevyToUi::MaterialProgress {
            done: 29,
            total: 29,
        });
        assert_eq!(bridge.read().materials, [29, 29]);
    }

    #[test]
    fn depth_view_starts_disabled_and_queries_backend() {
        let (bridge, handle) = DioxusBridge::new();
        assert!(matches!(
            handle.try_recv(),
            Some(UiToBevy::GetDepthViewState)
        ));
        assert!(!bridge.get_shared_state().depth_view_available);
        bridge.set_depth_view(true);
        assert!(handle.try_recv().is_none());
        assert!(!bridge.get_shared_state().depth_view_enabled);
    }

    #[test]
    fn depth_view_waits_for_backend_acknowledgement() {
        let (bridge, handle) = DioxusBridge::new();
        let _ = handle.try_recv();
        handle.send(BevyToUi::DepthViewState {
            available: true,
            enabled: false,
            reason: None,
        });
        bridge.set_depth_view(true);
        assert!(matches!(
            handle.try_recv(),
            Some(UiToBevy::SetDepthView { enabled: true })
        ));
        assert!(!bridge.get_shared_state().depth_view_enabled);
        handle.send(BevyToUi::DepthViewState {
            available: true,
            enabled: true,
            reason: None,
        });
        assert!(bridge.get_shared_state().depth_view_enabled);
        bridge.set_depth_view(false);
        assert!(matches!(
            handle.try_recv(),
            Some(UiToBevy::SetDepthView { enabled: false })
        ));
        assert!(bridge.get_shared_state().depth_view_enabled);
    }

    #[test]
    fn depth_view_rejection_and_state_disable_future_requests() {
        let (bridge, handle) = DioxusBridge::new();
        let _ = handle.try_recv();
        let reason = "OpenGL/WebGL is unsupported.".to_string();
        handle.send(BevyToUi::DepthViewRejected {
            reason: reason.clone(),
        });
        handle.send(BevyToUi::DepthViewState {
            available: false,
            enabled: false,
            reason: Some(reason.clone()),
        });
        assert_eq!(bridge.get_shared_state().depth_view_reason, Some(reason));
        bridge.set_depth_view(true);
        assert!(handle.try_recv().is_none());
        assert!(!bridge.get_shared_state().depth_view_enabled);
    }
}
