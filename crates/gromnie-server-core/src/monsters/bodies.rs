//! The parts of monsters' bodies, with their armor and how likely a hit lands on each.
//!
//! All of it is from ACE World 0.9.296 (`weenie_properties_body_part`), and how it's used is
//! ACE's (`Entity/BodyPartTable.cs`). So are the names of the parts (`CombatBodyPart`). The
//! retail captures of January 2017 can't tell whether that was so: hardly anyone there attacked
//! the same monster at more than one height.

use super::PartRecord;

/// A part that's hit as often from behind.
fn part(part: u32, armor: u32, [high, medium, low]: [f32; 3]) -> PartRecord {
    PartRecord {
        part,
        armor,
        high,
        medium,
        low,
        high_behind: high,
        medium_behind: medium,
        low_behind: low,
    }
}

/// Head, chest, abdomen, upper arms, lower arms, hands, upper legs, lower legs and feet, with
/// these armors.
pub(super) fn upright(armor: [u32; 9]) -> Vec<PartRecord> {
    let chances = [
        [0.33, 0.0, 0.0],
        [0.44, 0.17, 0.0],
        [0.0, 0.17, 0.0],
        [0.23, 0.03, 0.0],
        [0.0, 0.3, 0.0],
        [0.0, 0.2, 0.0],
        [0.0, 0.13, 0.18],
        [0.0, 0.0, 0.6],
        [0.0, 0.0, 0.22],
    ];
    let parts = (0..).zip(armor).zip(chances);
    parts
        .map(|((number, armor), chances)| part(number, armor, chances))
        .collect()
}

/// Head, chest, abdomen, upper arms, lower arms, hands and tail. ACE World has other chances for
/// the left and the right side at the lowest height. These are in the middle.
pub(super) fn hollow_minion() -> Vec<PartRecord> {
    let sides =
        |number, armor, front, [high_behind, medium_behind, low_behind]: [f32; 3]| PartRecord {
            high_behind,
            medium_behind,
            low_behind,
            ..part(number, armor, front)
        };
    vec![
        part(0, 130, [0.33, 0.0, 0.0]),
        sides(1, 130, [0.44, 0.23, 0.0], [0.44, 0.17, 0.0]),
        sides(2, 130, [0.0, 0.23, 0.15], [0.0, 0.17, 0.45]),
        sides(3, 115, [0.23, 0.04, 0.15], [0.23, 0.03, 0.0]),
        sides(4, 115, [0.0, 0.3, 0.35], [0.0, 0.3, 0.1]),
        sides(5, 115, [0.0, 0.2, 0.25], [0.0, 0.2, 0.0]),
        sides(17, 115, [0.0, 0.0, 0.1], [0.0, 0.13, 0.45]),
    ]
}

/// Head, torso and tail
pub(super) fn rat() -> Vec<PartRecord> {
    vec![
        part(0, 8, [0.33, 0.4, 0.0]),
        part(16, 8, [0.67, 0.4, 0.75]),
        part(17, 8, [0.0, 0.2, 0.25]),
    ]
}

/// Head, front legs, front feet, rear legs, rear feet, torso and tail
pub(super) fn chicken() -> Vec<PartRecord> {
    let behind =
        |number, armor, front, [high_behind, medium_behind, low_behind]: [f32; 3]| PartRecord {
            high_behind,
            medium_behind,
            low_behind,
            ..part(number, armor, front)
        };
    let never = [0.0; 3];
    vec![
        behind(0, 20, [0.5, 0.2, 0.0], never),
        behind(10, 10, [0.2, 0.4, 0.5], never),
        behind(12, 10, [0.0, 0.0, 0.25], never),
        behind(13, 10, never, [0.3, 0.4, 0.5]),
        behind(15, 10, never, [0.0, 0.0, 0.25]),
        behind(16, 12, [0.3, 0.4, 0.25], [0.6, 0.5, 0.25]),
        behind(17, 10, never, [0.1, 0.1, 0.0]),
    ]
}

/// Head, hands, torso, arms and legs. Hits never land on its breath.
pub(super) fn mukkir() -> Vec<PartRecord> {
    vec![
        part(0, 100, [0.5, 0.0, 0.0]),
        part(5, 100, [0.15, 0.2, 0.0]),
        part(16, 100, [0.2, 0.4, 0.45]),
        part(18, 100, [0.15, 0.2, 0.1]),
        part(19, 100, [0.0, 0.2, 0.45]),
    ]
}
