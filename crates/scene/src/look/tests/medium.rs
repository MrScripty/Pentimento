//! Water and haze through the commands of the interface.

use super::*;
use pentimento_ipc::{Medium, MediumKind};

#[test]
fn water_is_changed_undone_saved_and_opened() {
    let folder = Folder::new();
    let mut app = studio();
    assert_eq!(state(&mut app).medium, None);
    send(&mut app, LookCommand::StartMedium(MediumKind::ClearWater));
    let water = Medium::new(MediumKind::ClearWater);
    assert_eq!(state(&mut app).medium, Some(water.clone()));
    let own = Medium {
        visibility: 12.0,
        color: Some([0.1, 0.4, 0.5]),
        ..water.clone()
    };
    send(&mut app, LookCommand::SetMedium(Some(own.clone())));
    assert_eq!(state(&mut app).medium, Some(own.clone()));
    // Another start is a step of its own.
    send(&mut app, LookCommand::StartMedium(MediumKind::Dust));
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(state(&mut app).medium, Some(own.clone()));

    let path = folder.0.join("water.pentimento");
    assert!(save(&mut app, &path));
    let mut other = studio();
    assert!(open(&mut other, &path));
    assert_eq!(state(&mut other).medium, Some(own.clone()));

    object(&mut app, SceneObjectCommand::Undo);
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(state(&mut app).medium, None);
    object(&mut app, SceneObjectCommand::Redo);
    assert_eq!(state(&mut app).medium, Some(water));
}

#[test]
fn impossible_water_is_refused_from_the_interface_and_from_a_file() {
    let mut app = studio();
    send(&mut app, LookCommand::StartMedium(MediumKind::Mist));
    let before = state(&mut app);
    let empty = Medium {
        visibility: 0.0,
        ..Medium::new(MediumKind::Mist)
    };
    let refused = refusal(&mut app, LookCommand::SetMedium(Some(empty.clone())));
    assert!(refused.contains("water or haze"));
    assert_eq!(state(&mut app), before);
    let mut document = serde_json::to_value(capture(app.world_mut()).unwrap()).unwrap();
    document["medium"] = serde_json::to_value(empty).unwrap();
    let document: LookDocument = serde_json::from_value(document).unwrap();
    assert!(document.validate().is_err());
}
