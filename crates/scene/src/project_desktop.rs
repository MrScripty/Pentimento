//! Desktop policy shared by the native frontends. Only a decision for the
//! exact state shown to the user may close or replace the current project.
use super::*;
use bevy::window::{PrimaryWindow, WindowCloseRequested};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::sync::Mutex;
use std::thread::JoinHandle;

#[path = "project_recovery.rs"]
mod recovery;

/// Native hosts using this plugin must disable WindowPlugin.close_when_requested.
/// The host still controls its exit policy when the last window disappears.
pub struct DesktopProjectPlugin;

/// One file-manager request or the reason the host could not read the selection.
/// The editor takes this after any pending save or discard decision. A request
/// supplied at launch leaves previous recovery copies for a normal launch.
#[derive(Resource)]
pub struct DesktopOpen(pub Result<PathBuf, String>);

impl Plugin for DesktopProjectPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(crate::ExportConfirmation::new(|paths| {
            let names = paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n");
            MessageDialog::new()
                .set_title("Replace existing export files?")
                .set_level(MessageLevel::Warning)
                .set_description(format!("Replace all of these files?\n{names}"))
                .set_buttons(MessageButtons::YesNo)
                .show()
                == MessageDialogResult::Yes
        }));
        app.init_resource::<Desktop>()
            .init_resource::<ProjectState>()
            .add_systems(Last, (requests, advance).chain());
    }
}

#[derive(Default, Resource)]
struct Desktop {
    started: bool,
    close: Option<Entity>,
    question: Option<Question>,
    recovery: Option<recovery::Session>,
}

enum Action {
    Close(Entity),
    Open(ProjectCommand),
    Recover(PathBuf),
}

struct Question {
    revision: ProjectRevision,
    action: Action,
    answer: Mutex<JoinHandle<bool>>,
}

impl Action {
    fn name(&self) -> &'static str {
        match self {
            Self::Close(_) => "Close",
            Self::Open(_) => "Open",
            Self::Recover(_) => "Recover",
        }
    }
    fn message(&self) -> String {
        match self {
            Self::Close(_) => "Discard unsaved changes and close Pentimento? Choose No to keep editing and save first.".into(),
            Self::Open(_) => "Discard unsaved changes and open another project? Choose No to keep editing and save first.".into(),
            Self::Recover(path) => format!("Open a recovery copy from an interrupted session?\n{}\nUse Save As to keep the recovered project.", path.display()),
        }
    }
}

fn ask(world: &mut World, action: Action, revision: ProjectRevision) {
    let message = action.message();
    let answer = std::thread::Builder::new()
        .name("project decision".into())
        .spawn(move || {
            MessageDialog::new()
                .set_level(MessageLevel::Warning)
                .set_title("Pentimento")
                .set_description(message)
                .set_buttons(MessageButtons::YesNo)
                .show()
                == MessageDialogResult::Yes
        });
    match answer {
        Ok(answer) => {
            world.resource_mut::<Desktop>().question = Some(Question {
                revision,
                action,
                answer: Mutex::new(answer),
            })
        }
        Err(e) => report(
            world,
            action.name(),
            Err(format!("Cannot show confirmation: {e}")),
        ),
    }
}

fn requests(
    mut messages: MessageReader<WindowCloseRequested>,
    main: Query<(), With<PrimaryWindow>>,
    mut desktop: ResMut<Desktop>,
    mut commands: Commands,
) {
    for request in messages.read() {
        if main.contains(request.window) {
            if desktop.question.is_none() {
                desktop.close = Some(request.window);
            }
        } else {
            commands.entity(request.window).try_despawn();
        }
    }
}

/// Headless hosts own their own replacement policy. Desktop Open always
/// crosses this boundary, including typed paths and keyboard shortcuts.
pub(super) fn intercept(world: &mut World, command: &ProjectCommand) -> bool {
    let Some(desktop) = world.get_resource::<Desktop>() else {
        return false;
    };
    if !matches!(
        command,
        ProjectCommand::Open { .. } | ProjectCommand::New { .. }
    ) {
        return false;
    }
    if desktop.question.is_some() || desktop.close.is_some() {
        report(
            world,
            "Project",
            Err("Finish the pending project decision first.".into()),
        );
        return true;
    }
    // New carries its own explicit discard decision and expected generation.
    if matches!(command, ProjectCommand::New { .. }) {
        return false;
    }
    decide(world, Action::Open(command.clone()));
    true
}

fn decide(world: &mut World, action: Action) {
    match project_revision(world) {
        Ok(revision) if world.resource::<ProjectState>().saved_revision() == Some(revision) => {
            apply(world, action);
        }
        Ok(revision) => ask(world, action, revision),
        Err(message) => report(world, action.name(), Err(message)),
    }
}

fn apply(world: &mut World, action: Action) {
    match action {
        Action::Close(window) => {
            discard_snapshot(world);
            if let Ok(entity) = world.get_entity_mut(window) {
                entity.despawn();
            }
        }
        Action::Open(command) => perform(world, &command),
        Action::Recover(path) => recovery::restore(world, path),
    }
}

fn answer(world: &mut World, action: Action, revision: ProjectRevision, approved: bool) {
    if !approved {
        report(
            world,
            action.name(),
            Err(format!(
                "{} cancelled. The current project is unchanged.",
                action.name()
            )),
        );
    } else if project_revision(world).ok() != Some(revision) {
        report(world, action.name(), Err("The project changed while confirmation was open. Your changes are intact. Try again.".into()));
    } else {
        apply(world, action);
    }
}

pub(super) fn discard_snapshot(world: &mut World) {
    if let Some(mut desktop) = world.get_resource_mut::<Desktop>()
        && let Some(session) = &mut desktop.recovery
    {
        session.discard();
    }
}

fn advance(world: &mut World) {
    if world.resource::<ProjectState>().file_operation_pending() {
        return;
    }
    if !world.resource::<Desktop>().started {
        let requested = world.contains_resource::<DesktopOpen>();
        let revision = project_revision(world).ok();
        if project_generation(world) == 0 && world.resource::<ProjectState>().owned.is_none() {
            world.resource_mut::<ProjectState>().saved_revision = revision;
        }
        world.resource_mut::<Desktop>().started = true;
        match recovery::Session::start() {
            Ok((session, previous)) => {
                world.resource_mut::<Desktop>().recovery = Some(session);
                if !requested && let (Some(path), Some(revision)) = (previous, revision) {
                    ask(world, Action::Recover(path), revision);
                }
            }
            Err(message) => report(world, "Autosave", Err(message)),
        }
    }
    let desktop = world.resource::<Desktop>();
    if desktop.question.is_none()
        && desktop.close.is_none()
        && let Some(DesktopOpen(path)) = world.remove_resource::<DesktopOpen>()
    {
        let path = path.and_then(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|_| "The project path must be valid Unicode.".to_owned())
        });
        match path {
            Ok(path) => decide(world, Action::Open(ProjectCommand::Open { path })),
            Err(reason) => report(world, "Open", Err(reason)),
        }
        return;
    }
    let mut desktop = world.resource_mut::<Desktop>();
    if let Some(question) = &desktop.question {
        if !question.answer.lock().unwrap().is_finished() {
            return;
        }
        let question = desktop.question.take().unwrap();
        let approved = question
            .answer
            .into_inner()
            .unwrap()
            .join()
            .unwrap_or(false);
        answer(world, question.action, question.revision, approved);
    } else if let Some(window) = desktop.close.take() {
        decide(world, Action::Close(window));
    } else if let Some(session) = &mut desktop.recovery
        && session.due()
    {
        recovery::checkpoint(world);
    }
}
