//! What the barber can change, in the way that the client's barber says it.
//!
//! The client doesn't say which choices a player made. It sends the IDs that
//! they stand for, so this finds the choices that have those IDs. If there are
//! none, someone made the IDs up.

use asheron_rs::enums::{Gender, HeritageGroup};
use asheron_rs::gameactions::CharacterFinishBarber;
use asheron_rs::gameevents::CharacterStartBarber;
use asheron_rs::types::DataId;

use super::tables::{Changes, HairStyle, LookTable, pick};
use super::{Garment, Hue, Looks};
use crate::appearance::CharacterSetup;

/// The setup of a body, and what replaces it for a player who doesn't want its
/// crown or flames. The client has these numbers, but its data file doesn't. The
/// names are from ACE's `SetupConst`.
const WITHOUT_EFFECT: [(u32, u32); 8] = [
    (0x0200_196F, 0x0200_1A5F), // UmbraenMaleCrown
    (0x0200_1970, 0x0200_1A5E), // UmbraenFemaleCrown
    (0x0200_196E, 0x0200_1A5D), // PenumbraenMaleCrown
    (0x0200_196D, 0x0200_1A5C), // PenumbraenFemaleCrown
    (0x0200_1A9C, 0x0200_1A9E), // UndeadMaleSkeleton
    (0x0200_1A9D, 0x0200_1A96), // UndeadMaleZombie
    (0x0200_1AA0, 0x0200_1A9F), // UndeadFemaleSkeleton
    (0x0200_1AA1, 0x0200_1AA2), // UndeadFemaleZombie
];
/// `UndeadMaleSkeleton` and `UndeadFemaleSkeleton`
const SKELETONS: [u32; 2] = [0x0200_1A9C, 0x0200_1AA0];

/// How an Empyrean moves who walks instead of floating: the client's
/// `EmpyreanMaleMotionDID` and `EmpyreanFemaleMotionDID`.
fn earthbound(setup: CharacterSetup) -> Option<u32> {
    if setup.heritage_group != HeritageGroup::Empyrean as u32 {
        return None;
    }
    Some(match setup.gender == Gender::Female as u32 {
        true => 0x0900_020D,
        false => 0x0900_020E,
    })
}

impl Looks {
    /// The setup and the motion table of someone with this body, if they aren't
    /// those of the heritage and gender.
    pub(super) fn body(
        &self,
        hair: &HairStyle,
        setup: CharacterSetup,
    ) -> (Option<u32>, Option<u32>) {
        if !self.without_effect {
            return (hair.setup_id, None);
        }
        let setup_id = hair.setup_id.unwrap_or(setup.setup_id);
        let replaced = WITHOUT_EFFECT.iter().find(|(with, _)| *with == setup_id);
        let replaced = replaced.map(|(_, without)| *without);
        (replaced.or(hair.setup_id), earthbound(setup))
    }
}

/// What both of the barber's messages say. All IDs are whole.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Form {
    base_palette: u32,
    head: Head,
    /// Textures, and which ones they replace.
    eyes: (u32, u32),
    nose: (u32, u32),
    mouth: (u32, u32),
    skin_palette: u32,
    hair_palette: u32,
    eyes_palette: u32,
}

/// What depends on the hair style.
#[derive(Clone, Debug, PartialEq)]
struct Head {
    model: u32,
    texture: (u32, u32),
    setup_id: u32,
    /// The first is 1 for Empyreans who walk. The second one isn't used.
    options: (i32, i32),
}

impl From<&CharacterFinishBarber> for Form {
    fn from(message: &CharacterFinishBarber) -> Self {
        let texture = |new: &DataId, old: &DataId| (new.0, old.0);
        Self {
            base_palette: message.base_palette.0,
            head: Head {
                model: message.head_object.0,
                texture: texture(&message.head_texture, &message.default_head_texture),
                setup_id: message.setup_id.0,
                options: (message.option1, message.option2),
            },
            eyes: texture(&message.eyes_texture, &message.default_eyes_texture),
            nose: texture(&message.nose_texture, &message.default_nose_texture),
            mouth: texture(&message.mouth_texture, &message.default_mouth_texture),
            skin_palette: message.skin_palette.0,
            hair_palette: message.hair_palette.0,
            eyes_palette: message.eyes_palette.0,
        }
    }
}

impl From<Form> for CharacterStartBarber {
    fn from(form: Form) -> Self {
        Self {
            base_palette: DataId(form.base_palette),
            head_object: DataId(form.head.model),
            head_texture: DataId(form.head.texture.0),
            default_head_texture: DataId(form.head.texture.1),
            eyes_texture: DataId(form.eyes.0),
            default_eyes_texture: DataId(form.eyes.1),
            nose_texture: DataId(form.nose.0),
            default_nose_texture: DataId(form.nose.1),
            mouth_texture: DataId(form.mouth.0),
            default_mouth_texture: DataId(form.mouth.1),
            skin_palette: DataId(form.skin_palette),
            hair_palette: DataId(form.hair_palette),
            eyes_palette: DataId(form.eyes_palette),
            setup_id: DataId(form.head.setup_id),
            option1: form.head.options.0,
            option2: form.head.options.1,
        }
    }
}

impl LookTable {
    /// What the client's barber has for `looks`, or `None` if nobody can choose
    /// them. This does what `gmBarberUI::ListenToElementMessage` and
    /// `ACCharGenData::GenerateBaseAppearanceData` do.
    pub(crate) fn form(&self, looks: &Looks, setup: CharacterSetup) -> Option<Form> {
        let hair = pick(&self.hair_styles, looks.hair_style)?;
        let hair_colors = pick(&self.hair_colors, looks.hair_color)?;
        Some(Form {
            base_palette: self.base_palette,
            head: head(hair, looks, setup),
            eyes: face_texture(pick(&self.eyes, looks.eyes)?.on(hair), hair),
            nose: face_texture(pick(&self.noses, looks.nose)?, hair),
            mouth: face_texture(pick(&self.mouths, looks.mouth)?, hair),
            skin_palette: looks.skin_hue?.palette(&self.skins)?,
            hair_palette: looks.hair_hue?.palette(hair_colors)?,
            eyes_palette: *pick(&self.eye_colors, looks.eye_color)?,
        })
    }

    /// `looks`, or the first of everything if nobody can choose those, in the
    /// same clothes. `None` if there's nothing to choose from.
    pub(crate) fn valid_looks(
        &self,
        looks: Option<&Looks>,
        setup: CharacterSetup,
    ) -> Option<Looks> {
        let is_valid = |looks: &Looks| self.form(looks, setup).is_some();
        if let Some(looks) = looks.filter(|looks| is_valid(looks)) {
            return Some(looks.clone());
        }
        let clothes = |garment: fn(&Looks) -> &Garment| {
            let nothing = Garment {
                style: u32::MAX,
                palette_template: 0,
                hue: None,
            };
            looks.map_or(nothing, |looks| garment(looks).clone())
        };
        let shades = self.hair_colors.first()?;
        let first = Looks {
            eyes: 0,
            nose: 0,
            mouth: 0,
            hair_style: 0,
            hair_color: 0,
            eye_color: 0,
            skin_hue: Some(Hue::of_place(0, self.skins.len())),
            hair_hue: Some(Hue::of_place(0, shades.len())),
            hat: clothes(|looks| &looks.hat),
            shirt: clothes(|looks| &looks.shirt),
            trousers: clothes(|looks| &looks.trousers),
            shoes: clothes(|looks| &looks.shoes),
            without_effect: false,
        };
        is_valid(&first).then_some(first)
    }

    /// What `looks` become with what the client's barber sent. `None` if no
    /// choices have that. Where more than one has, it keeps the present one: the
    /// client doesn't say what a Gear Knight's body is, for example.
    pub(crate) fn restyle(
        &self,
        looks: &Looks,
        form: &Form,
        setup: CharacterSetup,
    ) -> Option<Looks> {
        let mut new = looks.clone();
        for without_effect in [looks.without_effect, !looks.without_effect] {
            new.without_effect = without_effect;
            let style = find(looks.hair_style, &self.hair_styles, |hair| {
                head(hair, &new, setup) == form.head
            });
            if let Some(style) = style {
                new.hair_style = style;
                break;
            }
        }
        let hair = pick(&self.hair_styles, new.hair_style)?;
        new.eyes = find(looks.eyes, &self.eyes, |eyes| {
            face_texture(eyes.on(hair), hair) == form.eyes
        })?;
        new.nose = find(looks.nose, &self.noses, |nose| {
            face_texture(nose, hair) == form.nose
        })?;
        new.mouth = find(looks.mouth, &self.mouths, |mouth| {
            face_texture(mouth, hair) == form.mouth
        })?;
        new.eye_color = find(looks.eye_color, &self.eye_colors, |color| {
            *color == form.eyes_palette
        })?;
        new.skin_hue = Some(find_hue(looks.skin_hue, &self.skins, form.skin_palette)?);
        new.hair_color = find(looks.hair_color, &self.hair_colors, |shades| {
            shades.contains(&form.hair_palette)
        })?;
        let shades = pick(&self.hair_colors, new.hair_color)?;
        new.hair_hue = Some(find_hue(looks.hair_hue, shades, form.hair_palette)?);
        // This also checks the rest.
        (self.form(&new, setup)? == *form).then_some(new)
    }
}

fn head(hair: &HairStyle, looks: &Looks, setup: CharacterSetup) -> Head {
    let is = |heritage: HeritageGroup| setup.heritage_group == heritage as u32;
    let is_olthoi = is(HeritageGroup::Olthoi) || is(HeritageGroup::OlthoiAcid);
    let is_gearknight = is(HeritageGroup::Gearknight);
    let model = hair.changes.parts.first().map(|(_, model)| *model);
    let texture = hair.changes.textures.first();
    let texture = texture.map(|(_, old, new)| (*new, *old));
    let (setup_id, motion_table_id) = looks.body(hair, setup);
    Head {
        model: model.filter(|_| !is_gearknight).unwrap_or_default(),
        texture: texture
            .filter(|_| !is_gearknight && !is_olthoi)
            .unwrap_or_default(),
        setup_id: setup_id.unwrap_or(setup.setup_id),
        options: (motion_table_id.is_some().into(), 0),
    }
}

/// The new and the old texture of an eye strip, nose or mouth. Skeletons have
/// their own.
fn face_texture(changes: &Changes, hair: &HairStyle) -> (u32, u32) {
    let is_skeleton = hair.setup_id.is_some_and(|id| SKELETONS.contains(&id));
    let second = changes.textures.get(1).filter(|_| is_skeleton);
    let texture = second.or(changes.textures.first());
    texture.map_or((0, 0), |(_, old, new)| (*new, *old))
}

/// The place of the choice that fits, preferably `present`.
fn find<T>(present: u32, choices: &[T], fits: impl Fn(&T) -> bool) -> Option<u32> {
    if pick(choices, present).is_some_and(&fits) {
        return Some(present);
    }
    choices.iter().position(fits)?.try_into().ok()
}

/// A hue that picks `palette`, preferably `present`.
fn find_hue(present: Option<Hue>, palettes: &[u32], palette: u32) -> Option<Hue> {
    let picks = |hue: &Hue| hue.palette(palettes) == Some(palette);
    present.filter(picks).or_else(|| {
        let place = palettes.iter().position(|other| *other == palette)?;
        Some(Hue::of_place(place, palettes.len()))
    })
}

#[cfg(test)]
mod tests {
    use super::super::tables::Eyes;
    use super::*;

    const HEAD: u8 = 16;

    fn textures(news: &[u32]) -> Changes {
        let textures = news.iter().map(|new| (HEAD, new + 0x100, *new));
        Changes {
            textures: textures.collect(),
            parts: Vec::new(),
        }
    }

    fn hair(head: u32, setup_id: Option<u32>) -> HairStyle {
        HairStyle {
            bald: false,
            setup_id,
            changes: Changes {
                parts: vec![(HEAD, head)],
                ..textures(&[head + 0x1000])
            },
        }
    }

    fn table(hair_styles: Vec<HairStyle>) -> LookTable {
        let eyes = |news| Eyes {
            changes: textures(news),
            changes_if_bald: textures(&[]),
        };
        LookTable {
            base_palette: 1,
            skins: (10..40).collect(),
            hair_colors: vec![(40..53).collect(), (60..67).collect()],
            eye_colors: vec![70, 71],
            hair_styles,
            eyes: vec![eyes(&[80, 81]), eyes(&[82, 83])],
            noses: vec![textures(&[84, 85]), textures(&[86, 87])],
            mouths: vec![textures(&[88]), textures(&[89])],
            ..LookTable::default()
        }
    }

    fn setup(heritage: HeritageGroup, gender: Gender) -> CharacterSetup {
        CharacterSetup::from_heritage_gender(heritage, gender)
    }

    fn looks(table: &LookTable, setup: CharacterSetup) -> Looks {
        table.valid_looks(None, setup).unwrap()
    }

    #[test]
    fn every_choice_can_be_told_from_its_form() {
        let setup = setup(HeritageGroup::Aluvian, Gender::Male);
        let table = table(vec![hair(1, None), hair(2, None)]);
        let first = Looks {
            skin_hue: Some(Hue::of_place(0, 30)),
            hair_hue: Some(Hue::of_place(0, 7)),
            ..looks(&table, setup)
        };
        for (place, hue) in (0..30).map(|i| (i, Hue::of_place(i, 30))) {
            assert_eq!(hue.palette(&table.skins), Some(10 + place as u32));
            let new = Looks {
                skin_hue: Some(hue),
                hair_hue: Some(Hue::of_place(place % 7, 7)),
                hair_color: 1,
                hair_style: 1,
                eyes: 1,
                nose: 1,
                mouth: 1,
                eye_color: 1,
                ..first.clone()
            };
            let form = table.form(&new, setup).unwrap();
            assert_eq!(table.restyle(&first, &form, setup), Some(new));
        }
    }

    #[test]
    fn a_new_look_has_the_first_of_everything() {
        let setup = setup(HeritageGroup::Aluvian, Gender::Male);
        let table = table(vec![hair(1, None), hair(2, None)]);
        let form = table.form(&looks(&table, setup), setup).unwrap();
        let palettes = (form.skin_palette, form.hair_palette, form.eyes_palette);
        assert_eq!(palettes, (10, 40, 70));
        assert_eq!((form.head.model, form.eyes.0), (1, 80));
    }

    #[test]
    fn what_stays_the_same_keeps_its_exact_hue() {
        let setup = setup(HeritageGroup::Aluvian, Gender::Male);
        let table = table(vec![hair(1, None)]);
        let old = Looks {
            skin_hue: Hue::from_bits(0.123_f64.to_bits()),
            ..looks(&table, setup)
        };
        let form = table.form(&old, setup).unwrap();
        assert_eq!(table.restyle(&old, &form, setup), Some(old));
    }

    #[test]
    fn skeletons_have_other_faces() {
        let setup = setup(HeritageGroup::Undead, Gender::Female);
        let skeleton = 0x0200_1AA0;
        let table = table(vec![hair(1, Some(0x0200_1AA1)), hair(2, Some(skeleton))]);
        let mut looks = looks(&table, setup);
        let face = |looks: &Looks| {
            let form = table.form(looks, setup).unwrap();
            (form.eyes, form.nose, form.mouth)
        };
        assert_eq!(face(&looks), ((80, 0x150), (84, 0x154), (88, 0x158)));
        looks.hair_style = 1;
        // There's only one kind of mouth here.
        assert_eq!(face(&looks), ((81, 0x151), (85, 0x155), (88, 0x158)));
        // Still without flames
        looks.without_effect = true;
        assert_eq!(face(&looks), ((81, 0x151), (85, 0x155), (88, 0x158)));
    }

    #[test]
    fn some_heritages_can_turn_off_an_effect() {
        use HeritageGroup::*;
        let body = |setup: CharacterSetup, hair_setup, without_effect| {
            let table = table(vec![hair(1, hair_setup)]);
            let looks = Looks {
                without_effect,
                ..looks(&table, setup)
            };
            let form = table.form(&looks, setup).unwrap();
            // It's found again from either side.
            for other in [true, false] {
                let present = Looks {
                    without_effect: other,
                    ..looks.clone()
                };
                let new = table.restyle(&present, &form, setup).unwrap();
                assert_eq!(table.form(&new, setup).unwrap(), form);
            }
            let look = table.look(&looks, setup, &[]).unwrap();
            assert_eq!(look.setup_id.unwrap_or(setup.setup_id), form.head.setup_id);
            let options = form.head.options;
            (form.head.setup_id, look.motion_table_id, options)
        };
        // The numbers in the client
        for (heritage, gender, hair, with, without) in [
            (Shadowbound, Gender::Male, None, 0x0200_196F, 0x0200_1A5F),
            (Shadowbound, Gender::Female, None, 0x0200_1970, 0x0200_1A5E),
            (Penumbraen, Gender::Male, None, 0x0200_196E, 0x0200_1A5D),
            (Penumbraen, Gender::Female, None, 0x0200_196D, 0x0200_1A5C),
            (
                Undead,
                Gender::Male,
                Some(0x0200_1A9C),
                0x0200_1A9C,
                0x0200_1A9E,
            ),
            (
                Undead,
                Gender::Male,
                Some(0x0200_1A9D),
                0x0200_1A9D,
                0x0200_1A96,
            ),
            (
                Undead,
                Gender::Female,
                Some(0x0200_1AA0),
                0x0200_1AA0,
                0x0200_1A9F,
            ),
            (
                Undead,
                Gender::Female,
                Some(0x0200_1AA1),
                0x0200_1AA1,
                0x0200_1AA2,
            ),
            // These have none.
            (Aluvian, Gender::Male, None, 0x0200_0001, 0x0200_0001),
            (
                Tumerok,
                Gender::Male,
                Some(0x0200_1A1A),
                0x0200_1A1A,
                0x0200_1A1A,
            ),
        ] {
            let setup = setup(heritage, gender);
            assert_eq!(body(setup, hair, false), (with, None, (0, 0)));
            assert_eq!(body(setup, hair, true), (without, None, (0, 0)));
        }
        for (gender, setup_id, motion) in [
            (Gender::Male, 0x0200_1A16, 0x0900_020E),
            (Gender::Female, 0x0200_1A10, 0x0900_020D),
        ] {
            let setup = setup(Empyrean, gender);
            assert_eq!(body(setup, None, false), (setup_id, None, (0, 0)));
            let earthbound = (setup_id, Some(motion), (1, 0));
            assert_eq!(body(setup, None, true), earthbound);
        }
    }

    #[test]
    fn a_body_that_the_client_doesnt_send_stays_as_it_is() {
        let table = table(vec![hair(1, None), hair(2, None)]);
        for (heritage, model) in [
            (HeritageGroup::Gearknight, 0),
            (HeritageGroup::Olthoi, 2),
            (HeritageGroup::OlthoiAcid, 2),
        ] {
            let setup = setup(heritage, Gender::Male);
            let old = Looks {
                hair_style: 1,
                ..looks(&table, setup)
            };
            let form = table.form(&old, setup).unwrap();
            assert_eq!((form.head.model, form.head.texture), (model, (0, 0)));
            assert_eq!(table.restyle(&old, &form, setup), Some(old));
        }
    }
}
