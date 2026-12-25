use super::*;
use pentimento_ipc::MediumKind;

#[test]
fn water_takes_red_away_first_and_is_opaque_at_its_visibility() {
    let water = Medium::new(MediumKind::ClearWater);
    let numbers = Numbers::of(&water);
    let lost = numbers.extinction;
    assert!(lost.x > 1.8 * lost.z && lost.y > lost.z, "{lost}");
    let shares = lost / lost.x;
    assert!(
        (shares.y - 0.5).abs() < 0.01 && (shares.z - 0.42).abs() < 0.01,
        "{shares}"
    );
    let far = numbers.color * numbers.own;
    let wanted = Vec3::new(0.014, 0.19, 0.295);
    assert!((far - wanted).abs().max_element() < 0.002, "{far}");
    let left = (-lost.min_element() * water.visibility).exp();
    assert!((left - 0.02).abs() < 1.0e-3, "{left}");
    let mist = Numbers::of(&Medium::new(MediumKind::Mist)).extinction;
    assert_eq!(mist.x, mist.z, "mist has no colour");
}

#[test]
fn every_start_is_possible_and_other_values_are_not() {
    let kinds = [
        MediumKind::ClearWater,
        MediumKind::MurkyWater,
        MediumKind::Mist,
        MediumKind::Dust,
    ];
    for kind in kinds {
        validate(&Medium::new(kind)).unwrap();
    }
    let damages: [fn(&mut Medium); 7] = [
        |m| m.visibility = 0.0,
        |m| m.start = f32::NAN,
        |m| m.tint[1] = 1.1,
        |m| m.color = Some([0.0, -0.1, 0.0]),
        |m| m.scattering = f32::INFINITY,
        |m| m.specks = 2.0,
        |m| m.speck_size = 0.0,
    ];
    for damage in damages {
        let mut medium = Medium::new(MediumKind::Mist);
        damage(&mut medium);
        assert!(validate(&medium).is_err(), "{medium:?}");
    }
}
