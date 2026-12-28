//! Finder sends Open Documents to the running application, including on
//! first launch. Keep winit's application delegate and handle only this event.

use bevy::prelude::*;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_core_services::{kAEOpenDocuments, kCoreEventClass, keyDirectObject};
use objc2_foundation::{MainThreadMarker, NSAppleEventDescriptor, NSAppleEventManager, NSObject};
use pentimento_scene::DesktopOpen;
use std::{cell::RefCell, collections::VecDeque, path::PathBuf};

fn project(event: &NSAppleEventDescriptor) -> Result<PathBuf, String> {
    let Some(files) = event.paramDescriptorForKeyword(keyDirectObject) else {
        return Err("Finder did not supply a file.".into());
    };
    if files.numberOfItems() != 1 {
        return Err("Open one Pentimento project at a time.".into());
    }
    // Apple event list indices start at one. Ask Foundation to coerce an
    // alias or URL to a file URL before interpreting its filesystem path.
    files
        .descriptorAtIndex(1)
        .and_then(|file| file.fileURLValue())
        .filter(|url| url.isFileURL())
        .and_then(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()))
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "Select a local Pentimento project in Finder.".into())
}

define_class!(
    // SAFETY: NSObject requires no custom initialization beyond init. The
    // queue is main-thread-only and owns all Rust values passed to Bevy.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "PentimentoDocumentHandler"]
    #[ivars = RefCell<VecDeque<DesktopOpen>>]
    struct Handler;

    impl Handler {
        // SAFETY: This is the two-descriptor signature of an Apple event
        // handler. A sender which requests no reply may pass a nil reply.
        #[unsafe(method(openDocuments:withReplyEvent:))]
        fn open_documents(
            &self,
            event: &NSAppleEventDescriptor,
            _reply: Option<&NSAppleEventDescriptor>,
        ) {
            let request = DesktopOpen(project(event));
            self.ivars().borrow_mut().push_back(request);
        }
    }
);

struct Registration(Retained<Handler>);

impl Drop for Registration {
    fn drop(&mut self) {
        NSAppleEventManager::sharedAppleEventManager()
            .removeEventHandlerForEventClass_andEventID(kCoreEventClass, kAEOpenDocuments);
    }
}

pub fn install(app: &mut App) {
    let main = MainThreadMarker::new().expect("The macOS editor requires the main thread");
    let object = Handler::alloc(main).set_ivars(RefCell::default());
    // SAFETY: NSObject.init returns an initialized instance of our subclass.
    let handler: Retained<Handler> = unsafe { msg_send![super(object), init] };
    // SAFETY: The selector matches Handler's method above. Registration
    // keeps the object alive until the manager has removed the handler.
    unsafe {
        NSAppleEventManager::sharedAppleEventManager()
            .setEventHandler_andSelector_forEventClass_andEventID(
                &handler,
                sel!(openDocuments:withReplyEvent:),
                kCoreEventClass,
                kAEOpenDocuments,
            );
    }
    app.world_mut().insert_non_send(Registration(handler));
    app.add_systems(First, forward);
}

fn forward(
    registration: NonSend<Registration>,
    pending: Option<Res<DesktopOpen>>,
    mut commands: Commands,
) {
    if pending.is_none()
        && let Some(request) = registration.0.ivars().borrow_mut().pop_front()
    {
        commands.insert_resource(request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSString, NSURL};

    #[test]
    fn finder_supplies_one_file_url_without_losing_spaces_or_percent_signs() {
        type Descriptor = NSAppleEventDescriptor;
        let event =
            Descriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
                kCoreEventClass,
                kAEOpenDocuments,
                None,
                -1,
                0,
            );
        assert!(project(&event).is_err());
        let list = Descriptor::listDescriptor();
        let path = "/tmp/Sketch 75% — 青.pentimento";
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let file = Descriptor::descriptorWithFileURL(&url);
        list.insertDescriptor_atIndex(&file, 1);
        event.setParamDescriptor_forKeyword(&list, keyDirectObject);
        assert_eq!(project(&event), Ok(PathBuf::from(path)));
        list.insertDescriptor_atIndex(&file, 2);
        event.setParamDescriptor_forKeyword(&list, keyDirectObject);
        assert!(project(&event).is_err());
    }
}
