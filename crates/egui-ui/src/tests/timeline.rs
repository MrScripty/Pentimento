use super::*;

#[test]
fn a_joint_and_key_are_created_through_the_named_controls() {
    let mut h = Harness::new();
    let mut state = TimelineState {
        weight_preview: None,
        object: "box".into(),
        unavailable: None,
        bones: vec![],
        shapes: vec![],
        clips: vec![],
        clip: None,
        seconds: 0.,
        playing: false,
        center: [1., 0., 0.],
        extent: [1.; 3],
    };
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(state.clone()))));
    h.settle();
    h.unfold("Animation");
    assert!(
        matches!(&h.click("Add root joint")[..], [UiToBevy::Timeline {
        object,action:TimelineAction::Edit {edit: AnimationEdit::Joint {parent:None,position:[1.,0.,0.],..}}
    }] if object=="box")
    );
    state.bones.push(TimelineBone {
        name: "Root".into(),
        parent: None,
        translation: [1., 0., 0.],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
    });
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(state))));
    h.settle();
    assert!(
        matches!(&h.click("Set key")[..], [UiToBevy::Timeline { action: TimelineAction::Edit {
        edit:AnimationEdit::Key{clip, seconds:0.,target:AnimationTarget::Translation(0),values,..}
    },.. }] if clip=="Clip 1" && values==&[1.,0.,0.])
    );
}

fn loaded() -> Harness {
    let mut h = Harness::new();
    let motion = TimelineTrack {
        target: AnimationTarget::Translation(0),
        interpolation: Interpolation::CubicSpline,
        tangents: Some(KeyTangents {
            incoming: vec![0., 1., 0.],
            outgoing: vec![0., 2., 0.],
        }),
        keys: vec![0., 0.5, 1.],
    };
    let size = TimelineTrack {
        target: AnimationTarget::Scale(0),
        interpolation: Interpolation::Step,
        tangents: None,
        keys: vec![0., 0.5, 0.75],
    };
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(TimelineState {
        weight_preview: None,
        object: "bud".into(),
        unavailable: None,
        bones: vec![TimelineBone {
            name: "Stem".into(),
            parent: None,
            translation: [0., 0.25, 0.],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        }],
        shapes: vec![],
        clips: vec![TimelineClip {
            name: "Grow".into(),
            keys: vec![0., 0.5, 0.75, 1.],
            tracks: vec![motion, size],
        }],
        clip: Some("Grow".into()),
        seconds: 0.5,
        playing: false,
        center: [0.; 3],
        extent: [1.; 3],
    }))));
    h.settle();
    h.key_with(egui::Key::K, COMMAND);
    h.settle();
    assert!(h.has("Set key"));
    h
}

fn action(commands: Vec<UiToBevy>) -> TimelineAction {
    let mut found = commands.into_iter().filter_map(|m| match m {
        UiToBevy::Timeline { object, action } if object == "bud" => Some(action),
        _ => None,
    });
    let action = found.next().expect("missing timeline action");
    assert!(found.next().is_none());
    action
}

fn edit(h: &mut Harness, button: &str) -> AnimationEdit {
    match action(h.click(button)) {
        TimelineAction::Edit { edit } => edit,
        other => panic!("unexpected timeline action {other:?}"),
    }
}

#[test]
fn ruler_snaps_and_steps_to_keys_from_multiple_channels() {
    let mut h = loaded();
    let at = h.control_as(Role::Slider, "Playhead").rect.center() + egui::vec2(4., 0.);
    assert_eq!(
        action(h.press(at)),
        TimelineAction::Seek {
            clip: "Grow".into(),
            seconds: 0.5
        }
    );
    assert_eq!(
        action(h.key(egui::Key::ArrowRight)),
        TimelineAction::Seek {
            clip: "Grow".into(),
            seconds: 0.75
        }
    );
    assert_eq!(
        action(h.click("Previous key")),
        TimelineAction::Seek {
            clip: "Grow".into(),
            seconds: 0.
        }
    );
    assert_eq!(
        action(h.click("Play")),
        TimelineAction::Play {
            clip: "Grow".into()
        }
    );
    h.snapshot.timeline.as_mut().unwrap().playing = true;
    h.settle();
    assert!(h.control("Set key").disabled);
    assert_eq!(action(h.click("Pause")), TimelineAction::Pause);
}

#[test]
fn moving_one_channel_can_share_a_time_and_a_collision_blocks_moving_all() {
    let mut h = loaded();
    h.unfold("Key timing");
    h.click("To (s)");
    h.enter("0.75");
    let target = Some(AnimationTarget::Translation(0));
    assert_eq!(
        edit(&mut h, "Move key"),
        AnimationEdit::MoveKey {
            clip: "Grow".into(),
            seconds: 0.5,
            to_seconds: 0.75,
            target,
        }
    );
    assert_eq!(
        edit(&mut h, "Delete key"),
        AnimationEdit::DeleteKey {
            clip: "Grow".into(),
            seconds: 0.5,
            target,
        }
    );
    h.choose("Affect: This channel", "All channels");
    h.settle();
    assert!(h.control("Move keys").disabled);
    assert!(h.control("Copy keys").disabled);
    h.click("To (s)");
    h.enter("2.5");
    assert_eq!(
        edit(&mut h, "Copy keys"),
        AnimationEdit::CopyKey {
            clip: "Grow".into(),
            seconds: 0.5,
            to_seconds: 2.5,
            target: None,
        }
    );
}

#[test]
fn channel_and_timing_controls_fit_the_object_dock() {
    let mut h = loaded();
    h.unfold("Key timing");
    h.unfold("Clip settings");
    h.size = egui::vec2(800., 900.);
    h.settle();
    for name in [
        "Playhead",
        "Value Z",
        "Set key",
        "To (s)",
        "Move key",
        "Copy clip",
    ] {
        let field = h.control(name);
        assert!(
            field.rect.right() <= h.size.x && field.rect.width() >= 40.,
            "{field:?}"
        );
    }
    pictures::save(&mut h, "key-timing", [800., 900.]);
}

#[test]
fn clip_edits_and_same_time_pose_changes_refresh_the_form() {
    let mut h = loaded();
    h.click("Value Y");
    h.enter("0.98");
    let key = |h: &mut Harness| match edit(h, "Set key") {
        AnimationEdit::Key { values, .. } => values,
        _ => panic!(),
    };
    assert_eq!(key(&mut h), [0., 0.98, 0.]);
    h.snapshot.timeline.as_mut().unwrap().bones[0].translation[1] = 0.98;
    h.settle();
    h.snapshot.timeline.as_mut().unwrap().bones[0].translation[1] = 0.25;
    h.settle();
    assert_eq!(key(&mut h), [0., 0.25, 0.]);
    h.unfold("Clip settings");
    h.click("Length (s)");
    h.enter("4");
    assert_eq!(
        edit(&mut h, "Retime clip"),
        AnimationEdit::RetimeClip {
            clip: "Grow".into(),
            duration: 4.
        }
    );
    h.click("Name");
    h.enter("Bloom");
    assert_eq!(
        edit(&mut h, "Copy clip"),
        AnimationEdit::CopyClip {
            clip: "Grow".into(),
            name: "Bloom".into()
        }
    );
}

#[test]
fn a_new_clip_cannot_replace_a_key_in_a_clip_with_a_matching_name() {
    let mut h = loaded();
    h.choose("Clip: Grow", "New clip…");
    h.click("Clip name");
    h.enter("Grow");
    h.settle();
    assert!(h.has("Clip name"));
    assert!(h.control("Set key").disabled);
    assert!(!h.has("Delete clip"));
    h.click("Clip name");
    h.enter("Grow slowly");
    let AnimationEdit::Key { clip, seconds, .. } = edit(&mut h, "Set key") else {
        panic!()
    };
    assert_eq!((clip.as_str(), seconds), ("Grow slowly", 0.));
}

#[test]
fn frame_rendering_uses_the_active_take_and_keeps_cancellation_tied_to_its_receipt() {
    let mut h = loaded();
    h.project();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.settle();
    h.click("Render frames…");
    h.settle();
    assert!(h.shows("Render animation"));
    assert!(h.has("Through last key"));
    assert!(!h.has("Replace an existing file"));
    for (name, value) in [
        ("FPS", "30"),
        ("Start (s)", "0.2"),
        ("Samples", "5"),
        ("Seed", "37"),
    ] {
        h.click(name);
        h.enter(value);
        h.settle();
    }
    h.click("Absolute local file path");
    let commands = h.enter("/tmp/flower.png");
    let [UiToBevy::RenderSequence(request)] = &commands[..] else {
        panic!("{commands:?}");
    };
    assert_eq!(request.expected_generation, u64::MAX.to_string());
    assert_eq!(request.object, "bud");
    assert_eq!(request.clip, "Grow");
    assert_eq!(request.path, "/tmp/flower.png");
    assert_eq!(
        request.range,
        FrameRange {
            start_seconds: 0.2,
            fps: 30.,
            frames: 25
        }
    );
    assert_eq!(request.profile.renderer, Renderer::PathTracer);
    assert_eq!((request.profile.samples, request.profile.seed), (5, 37));
    h.settle();
    assert!(matches!(
        &h.click("Stop rendering")[..],
        [UiToBevy::CancelSequence]
    ));
    h.receipt("Save", true, "Saved");
    h.settle();
    assert!(h.has("Stop rendering"));
    h.receipt("Render", false, "Cancelled");
    h.settle();
    assert!(h.shows("Cancelled"));
    assert!(
        matches!(&h.click("Render frames")[..], [UiToBevy::RenderSequence(next)] if next == request)
    );
    h.receipt("Render", true, "25 frames");
    h.settle();
    assert!(!h.has("Through last key"));
}

#[test]
fn curve_settings_edit_both_slopes_together_and_refresh_on_undo() {
    let mut h = loaded();
    h.unfold("Curve");
    assert!(h.control("Apply tangents").disabled);
    h.click("Link tangents");
    h.click("Outgoing Y");
    h.enter("2.75");
    let expected = AnimationEdit::SetTangents {
        clip: "Grow".into(),
        seconds: 0.5,
        target: AnimationTarget::Translation(0),
        incoming: vec![0., 2.75, 0.],
        outgoing: vec![0., 2.75, 0.],
    };
    assert_eq!(edit(&mut h, "Apply tangents"), expected);
    let before = h.snapshot.timeline.clone().unwrap();
    let mut after = before.clone();
    let tangents = after.clips[0].tracks[0].tangents.as_mut().unwrap();
    tangents.incoming[1] = 2.75;
    tangents.outgoing[1] = 2.75;
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(after))));
    h.settle();
    assert!(h.control("Apply tangents").disabled);
    h.click("Flatten");
    h.settle();
    assert!(!h.control("Apply tangents").disabled);
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(before))));
    h.settle();
    assert!(h.control("Apply tangents").disabled);
    assert!(matches!(
        edit(&mut h, "Smooth curve"),
        AnimationEdit::SmoothCurve {
            target: AnimationTarget::Translation(0),
            ..
        }
    ));
    assert!(matches!(
        edit(&mut h, "Step"),
        AnimationEdit::SetInterpolation {
            interpolation: Interpolation::Step,
            ..
        }
    ));
}

#[test]
fn skin_transfer_requires_a_current_preview_and_dismisses_the_guide() {
    let mut h = loaded();
    let mut state = h.snapshot.timeline.clone().unwrap();
    state.bones.push(TimelineBone {
        name: "Tip".into(),
        parent: Some(0),
        translation: [0., 0.5, 0.],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
    });
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(state.clone()))));
    let brush = WeightBrush {
        source: 0,
        destination: 1,
        amount: 0.5,
        center: [0.; 3],
        radius: 1.,
        hardness: 0.,
    };
    let preview = |brush| TimelineAction::PreviewWeights { brush };
    assert_eq!(action(h.click("Skin weights")), preview(Some(brush)));
    h.settle();
    assert!(h.control("Transfer weights").disabled);
    state.weight_preview = Some(WeightPreview {
        brush,
        vertices: 24,
        affected: 12,
        mean_transfer: 0.125,
        max_transfer: 0.25,
    });
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(state.clone()))));
    h.settle();
    assert!(h.shows("12 of 24 vertices"));
    assert_eq!(edit(&mut h, "Transfer weights"), brush.transfer());
    let reversed = WeightBrush {
        source: 1,
        destination: 0,
        ..brush
    };
    assert_eq!(action(h.click("Swap joints")), preview(Some(reversed)));
    h.settle();
    assert!(h.control("Transfer weights").disabled);
    state.weight_preview = Some(WeightPreview {
        brush: reversed,
        vertices: 24,
        affected: 0,
        mean_transfer: 0.,
        max_transfer: 0.,
    });
    h.tell(BevyToUi::TimelineChanged(Some(Box::new(state))));
    h.settle();
    assert!(h.control("Transfer weights").disabled);
    assert_eq!(action(h.click("Animation")), preview(None));
}

#[test]
fn multiple_actors_extend_the_range_unless_the_artist_set_a_frame_count() {
    let mut h = loaded();
    h.project();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.settle();
    let mut sent = h.click("Render frames…");
    sent.extend(h.frame(vec![]));
    assert!(
        matches!(&sent[..], [UiToBevy::GetSequenceClips {object}] if object=="bud"),
        "{sent:?}"
    );
    let catalog = other_clips();
    h.tell(BevyToUi::SequenceClips(SequenceClips {
        generation: "old".into(),
        ..catalog.clone()
    }));
    h.settle();
    assert!(!h.has("Other objects"));
    h.tell(BevyToUi::SequenceClips(catalog.clone()));
    h.settle();
    assert!(h.has("Other objects"));
    h.click("Cancel");
    h.settle();
    h.click("Render frames…");
    h.settle();
    assert!(
        !h.has("Other objects"),
        "A previous dialog's clip list leaked"
    );
    h.tell(BevyToUi::SequenceClips(catalog));
    h.unfold("Other objects");
    let count = |h: &Harness| {
        h.runtime
            .file_dialog
            .as_ref()
            .unwrap()
            .options
            .sequence
            .as_ref()
            .unwrap()
            .range
            .frames
    };
    assert_eq!(count(&h), 25);
    h.click("Use active clips");
    assert_eq!(count(&h), 73);
    h.click("Hold all poses");
    assert_eq!(count(&h), 25);
    h.choose("Leaf  ·  leaf: Hold pose", "Unroll  ·  2.000 s");
    assert_eq!(count(&h), 49);
    h.click("Frames");
    h.enter("25");
    h.click("Hold all poses");
    assert_eq!(count(&h), 25);
    h.click("Use active clips");
    assert_eq!(count(&h), 25, "Manual count must survive an exact fit");
    h.click("Through last key");
    assert_eq!(count(&h), 73);
    h.click("Absolute local file path");
    let commands = h.enter("/tmp/motion.png");
    let [UiToBevy::RenderSequence(request)] = &commands[..] else {
        panic!("{commands:?}")
    };
    assert_eq!(request.object, "bud");
    assert_eq!(
        request.additional,
        [ClipPlayback {
            id: "leaf".into(),
            clip: "Spin".into()
        }]
    );
}

fn other_clips() -> SequenceClips {
    SequenceClips {
        generation: u64::MAX.to_string(),
        object: "bud".into(),
        others: vec![AnimatedObject {
            id: "leaf".into(),
            name: "Leaf".into(),
            current: Some("Spin".into()),
            clips: vec![
                ClipSummary {
                    name: "Spin".into(),
                    end: 3.,
                },
                ClipSummary {
                    name: "Unroll".into(),
                    end: 2.,
                },
            ],
        }],
    }
}

#[test]
fn playing_together_uses_the_same_actors_for_scrubbing_and_rendering() {
    let mut h = loaded();
    h.project();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.settle();
    let mut sent = h.click("Play together");
    sent.extend(h.frame(vec![]));
    assert!(
        matches!(&sent[..], [UiToBevy::GetSequenceClips { object }] if object == "bud"),
        "{sent:?}"
    );
    h.tell(BevyToUi::SequenceClips(other_clips()));
    h.settle();
    h.click("Use active clips");
    h.settle();
    let clips = vec![ClipPlayback {
        id: "leaf".into(),
        clip: "Spin".into(),
    }];
    assert_eq!(
        action(h.click("Play")),
        TimelineAction::PlayTogether {
            clip: "Grow".into(),
            additional: clips.clone()
        }
    );
    assert_eq!(
        action(h.click("Next key")),
        TimelineAction::SeekTogether {
            clip: "Grow".into(),
            seconds: 0.75,
            additional: clips.clone(),
        }
    );
    h.click("Render frames…");
    h.settle();
    let sequence = h
        .runtime
        .file_dialog
        .as_ref()
        .unwrap()
        .options
        .sequence
        .as_ref()
        .unwrap();
    assert_eq!(sequence.range.frames, 73);
    assert_eq!(sequence.additional["leaf"].name, "Spin");
}
