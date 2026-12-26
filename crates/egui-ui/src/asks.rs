//! What the user asked for during one frame. The renderer owns the state, so the
//! sections only read it and collect commands here.
use pentimento_frontend_core::{
    live_layers::{EditedGraph, LiveLayers},
    material_graph::{MaskStack, MaterialGraph},
    object_surface::ObjectSurface,
};
use pentimento_ipc::{
    LiveLayerCommand, LookCommand, ModelingCommand, PaintCommand, PaintDynamics, PaintOperation,
    PaintedHeightCommand, SceneObjectCommand, SculptCommand, SculptOperation, UiToBevy,
    UvLayerCommand,
};

/// Work on layers that fill themselves. It shows at once and is sent from there.
enum LiveEdit {
    Open(EditedGraph),
    Close,
    Graph(MaterialGraph, Option<String>),
    Masks {
        mesh: u32,
        layer: u32,
        masks: MaskStack,
        run: Option<String>,
    },
}

/// Work on the nodes of the selected object's own material, which also shows at once.
pub(crate) enum SurfaceEdit {
    Start(MaterialGraph),
    Graph(MaterialGraph),
    Remove,
    Open,
    Close,
}

#[derive(Default)]
pub(crate) struct Asks {
    commands: Vec<UiToBevy>,
    live: Vec<LiveEdit>,
    surface: Vec<SurfaceEdit>,
}
impl Asks {
    pub(crate) fn send(&mut self, command: UiToBevy) {
        self.commands.push(command);
    }
    pub(crate) fn paint(&mut self, command: PaintCommand) {
        self.send(UiToBevy::PaintCommand(command));
    }
    pub(crate) fn dynamics(&mut self, dynamics: PaintDynamics) {
        self.paint(PaintCommand::SetDynamics { dynamics });
    }
    pub(crate) fn paint_operation(&mut self, operation: PaintOperation) {
        self.paint(PaintCommand::Operation { operation });
    }
    pub(crate) fn layers(&mut self, command: UvLayerCommand) {
        self.paint(PaintCommand::UvLayers { command });
    }
    pub(crate) fn live_layer(&mut self, command: LiveLayerCommand) {
        self.layers(UvLayerCommand::Live { command });
    }
    pub(crate) fn sculpt(&mut self, command: SculptCommand) {
        self.send(UiToBevy::SculptCommand(command));
    }
    pub(crate) fn sculpt_operation(&mut self, operation: SculptOperation) {
        self.sculpt(SculptCommand::Operation { operation });
    }
    pub(crate) fn modeling(&mut self, command: ModelingCommand) {
        self.send(UiToBevy::Modeling(command));
    }
    pub(crate) fn look(&mut self, command: LookCommand) {
        self.send(UiToBevy::LookCommand(command));
    }
    pub(crate) fn height(&mut self, command: PaintedHeightCommand) {
        self.send(UiToBevy::PaintedHeight(command));
    }
    pub(crate) fn objects(&mut self, command: SceneObjectCommand) {
        self.look(LookCommand::Object(command));
    }

    pub(crate) fn open_graph(&mut self, edited: EditedGraph) {
        self.live.push(LiveEdit::Open(edited));
    }
    pub(crate) fn close_graph(&mut self) {
        self.live.push(LiveEdit::Close);
    }
    /// Edits of one `run` in quick succession are undone together.
    pub(crate) fn graph(&mut self, graph: MaterialGraph, run: Option<String>) {
        self.live.push(LiveEdit::Graph(graph, run));
    }
    pub(crate) fn masks(&mut self, mesh: u32, layer: u32, masks: MaskStack, run: Option<String>) {
        self.live.push(LiveEdit::Masks {
            mesh,
            layer,
            masks,
            run,
        });
    }

    pub(crate) fn surface(&mut self, edit: SurfaceEdit) {
        self.surface.push(edit);
    }

    /// Applies the edits that show at once and gives everything to send.
    pub(crate) fn finish(
        mut self,
        live: &mut LiveLayers,
        surface: &mut ObjectSurface,
        now: f64,
    ) -> Vec<UiToBevy> {
        for edit in self.surface.drain(..) {
            match edit {
                SurfaceEdit::Start(graph) => surface.start(&graph),
                SurfaceEdit::Graph(graph) => surface.set_graph(graph),
                SurfaceEdit::Remove => surface.remove(),
                SurfaceEdit::Open => surface.open(),
                SurfaceEdit::Close => surface.close(),
            }
        }
        for edit in self.live.drain(..) {
            match edit {
                LiveEdit::Open(edited) => live.open(edited),
                LiveEdit::Close => live.close(),
                LiveEdit::Graph(graph, run) => live.set_graph(graph, run.as_deref(), now),
                LiveEdit::Masks {
                    mesh,
                    layer,
                    masks,
                    run,
                } => live.set_masks(mesh, layer, masks, run.as_deref(), now),
            }
        }
        let own = live.take_commands();
        self.commands
            .extend(own.into_iter().map(UiToBevy::PaintCommand));
        let own = surface.take_commands();
        self.commands
            .extend(own.into_iter().map(UiToBevy::LookCommand));
        self.commands
    }
}
