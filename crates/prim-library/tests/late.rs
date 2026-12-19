use prim_library::*;
use serde::Deserialize;

const SABRE_JSON: &str = include_str!("../data/class/sabre.json");

const FRAGMENT: &str = r#"
// Loom format profile regression fragment.
πcombat/hitbox := [ρ ∈ ℝ, x ∈ ℝ, y ∈ ℝ, z ∈ ℝ, d ∈ ℝ, s ∈ ℝ]
                -> λeffect/sabre/sabredawn/hitbox
                |- λcap/combat
                {
                    λconfig/hitbox/radius := ρ
                    λconfig/hitbox/offset_x := x
                    λconfig/hitbox/offset_y := y
                    λconfig/hitbox/offset_z := z
                    λconfig/hitbox/damage := d
                    λconfig/hitbox/stun := s
                }

πaction/cancel := [m ∈ Name, t ∈ List, e ∈ Id]
                -> λaction/cancel
                |- λcap/action
                {
                    λcancel/cancel := m
                    λcancel/actionable := m
                    λcancel/targets := t
                    λevent/e := e
                }

αName := [""]

λaction/Dreaming := {
    attack    := λattack/sabreDawn
    animation := λanimation/sabre/SabreDawn
    cooldown  := [60]

    timeline := @60 {
        startup  := [29]
        duration := [44]
        @29 : πcombat/hitbox[15.0, 0.0, 0.0, -7.5, 15, 1.0]
        @44 : πaction/cancel[
            Only,
            [λaction/BlueHour],
            λevent/action/cancel/BlueHour
        ]
    }
}
"#;

#[derive(Deserialize)]
struct SabreDocument {
    entries: Vec<SabreEntry>,
}

#[derive(Deserialize)]
struct SabreEntry {
    kind: String,
    action_def: Option<ActionDef>,
}

fn authored_dreaming() -> ActionDef {
    let document: SabreDocument = serde_json::from_str(SABRE_JSON).expect("Sabre data must parse");
    document
        .entries
        .into_iter()
        .filter(|entry| entry.kind == "Action")
        .filter_map(|entry| entry.action_def)
        .find(|action| action.id == LibraryId::new("action/Dreaming"))
        .expect("authored Sabre document contains action/Dreaming")
}

fn keyframe<'a>(action: &'a ActionDef, tick: u32) -> &'a ActionKeyframe {
    action
        .timeline
        .keyframes
        .iter()
        .find(|keyframe| keyframe.offset_ticks == tick)
        .unwrap_or_else(|| panic!("missing keyframe at {tick}"))
}

#[test]
fn late_fragment_lowers_to_source_backed_dreaming_data() {
    let document = lower_late(FRAGMENT).expect("Loom format fragment must lower");
    let action = document
        .actions
        .get(&LibraryId::new("action/Dreaming"))
        .expect("fragment defines action/Dreaming");
    let expected = authored_dreaming();

    assert_eq!(action.attack, expected.attack);
    assert_eq!(action.animation, expected.animation);
    assert_eq!(action.cooldown_ticks, expected.cooldown_ticks);
    assert_eq!(
        action.timeline.startup_ticks,
        expected.timeline.startup_ticks
    );
    assert_eq!(
        action.timeline.duration_ticks,
        expected.timeline.duration_ticks
    );

    let hitbox = keyframe(action, 29);
    let expected_hitbox = keyframe(&expected, 29);
    assert!(hitbox
        .effects
        .contains(&LibraryId::new("effect/sabre/sabredawn/hitbox")));
    for path in [
        "hitbox/radius",
        "hitbox/offset_x",
        "hitbox/offset_y",
        "hitbox/offset_z",
        "hitbox/damage",
        "hitbox/stun",
    ] {
        let path = ConfigPath::new(path);
        assert_eq!(
            hitbox.config.get(&path),
            expected_hitbox.config.get(&path),
            "config path {path} differs from source-backed data"
        );
    }

    let cancel = keyframe(action, 44);
    let expected_cancel = keyframe(&expected, 44);
    assert_eq!(cancel.events, expected_cancel.events);
    assert_eq!(cancel.cancel, expected_cancel.cancel);
}

#[test]
fn primitive_definitions_record_their_capability_and_target() {
    let document = lower_late(FRAGMENT).expect("Loom format fragment must lower");
    let hitbox = document
        .primitives
        .get("combat/hitbox")
        .expect("primitive definition is retained");
    assert_eq!(hitbox.target, LibraryId::new("effect/sabre/sabredawn/hitbox"));
    assert_eq!(hitbox.capability, LibraryId::new("cap/combat"));

    assert_eq!(
        document.cells.get("Name"),
        Some(&LateValue::List(vec![LateValue::Name(String::new())]))
    );
}

#[test]
fn wrong_sorts_are_rejected_instead_of_being_guessed() {
    let bad = r#"
αName := [""]
λaction/Broken := { attack := αName }
"#;
    assert!(lower_late(bad).is_err());

    let unknown = r#"
λaction/Broken := {
    timeline := @60 {
        @1 : πmissing/form[]
    }
}
"#;
    assert!(lower_late(unknown).is_err());
}

const SABRE_LATE: &str = include_str!("../data/class/sabre.late");

#[test]
fn full_sabre_late_lowers_to_the_json_oracle() {
    let lowered = lower_late(SABRE_LATE)
        .expect("source-backed Sabre late source must lower")
        .library;
    let expected: LibraryDocument =
        serde_json::from_str(SABRE_JSON).expect("Sabre JSON oracle must parse");
    assert_eq!(lowered, expected);
}

#[test]
fn lowered_sabre_late_builds_a_loadable_registry() {
    let lowered = lower_late(SABRE_LATE).expect("Sabre late source must lower").library;
    let json = serde_json::to_string(&lowered).expect("lowered document must serialize");
    let registry = FrameworkRegistry::from_json(&json).expect("lowered document must load");
    let loaded = RegistryHandle::new()
        .select_class("class/sabre")
        .load(&registry)
        .expect("lowered class/sabre must resolve");
    assert_eq!(loaded.actions.len(), 15);
    assert_eq!(loaded.config.text("source/class_id").unwrap(), Some("sabre"));
}
