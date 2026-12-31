//! Tailoring: putting the look of a piece of armor on another one.
//!
//! A kit takes the look off, which destroys that piece. What it makes has the look, and is used up
//! on the other piece. All of it is from the captures of January 2017, where a kit was used on 18
//! pieces of armor and what it made on 15, unless a comment says otherwise.
//!
//! Retail had more kits and tools, for all armor, clothes and weapons. Here, it's only this kit, and
//! only for girths.
//!
//! In the captures, armor that was made with Sandstone couldn't be changed: "The target is
//! retained!" Nothing here can be retained, so that isn't there.

use std::sync::Arc;

use crate::items::definitions::{
    ARMOR_TAILORING_KIT, CHAINMAIL_GIRTH, Definition, GIRTH_APPEARANCE, STUDDED_LEATHER_GIRTH,
};
use crate::items::own::Values;
use crate::items::{Item, Own, Stack};

/// The armor that can be tailored. The look of one only goes on another that covers the same, which
/// is ACE's rule (`Tailoring.cs`) and fits the captures. All of these do.
const GIRTHS: [u32; 2] = [STUDDED_LEATHER_GIRTH, CHAINMAIL_GIRTH];

/// What the player reads.
pub(crate) const OFF: &str = "You tailor the appearance off an existing piece of armor.";
pub(crate) const ONTO: &str = "You tailor the appearance onto a different piece of armor.";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tailoring {
    /// The armor is destroyed for its look.
    Off(Look),
    /// The armor gets this look.
    Onto(Look),
}

/// The two don't go together, or not now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Unsuited;

/// What one piece of armor has from another.
///
/// Whether it takes dye is also among that in retail. Here, all that can be tailored does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    name: Arc<str>,
    setup: u32,
    clothing: u32,
    /// `None` for the usual one, as in `Definition`.
    base_palette: Option<u32>,
    palette: u32,
    shade: f32,
    icon: u32,
}

/// `None` if the first isn't for tailoring.
pub(crate) fn find(source: &Item, target: &Item) -> Option<Result<Tailoring, Unsuited>> {
    let is_kit = match source.stack.class() {
        ARMOR_TAILORING_KIT => true,
        GIRTH_APPEARANCE => false,
        _ => return None,
    };
    // As in ACE, armor that someone wears can't be tailored. In the captures, nobody tried.
    let fits = GIRTHS.contains(&target.stack.class()) && target.is_in_pack();
    // Only an operator can make several of one. A kit takes one of them, but putting a look on
    // makes one item of the two, so the rest would be lost.
    let is_single = source.stack.amount == 1 && target.stack.amount == 1;
    let look = match is_kit {
        true => Look::of(&target.stack.definition),
        false => Look::taken(&source.stack).filter(|_| is_single),
    };
    let look = look.filter(|_| fits).ok_or(Unsuited);
    Some(look.map(|look| match is_kit {
        true => Tailoring::Off(look),
        false => Tailoring::Onto(look),
    }))
}

impl Tailoring {
    /// The class of what it makes, or changes. `target` is the armor.
    pub(crate) fn class(&self, target: &Stack) -> u32 {
        match self {
            Self::Off(_) => GIRTH_APPEARANCE,
            Self::Onto(_) => target.class(),
        }
    }

    /// What it makes of the armor. `definition` is that of the class above, without anything that
    /// the item has of its own. `None` if that's impossible.
    pub(crate) fn apply(&self, target: &Stack, definition: &Arc<Definition>) -> Option<Stack> {
        let (look, values, uses) = match self {
            Self::Off(look) => (look, Values::default(), None),
            Self::Onto(look) => {
                let own = target.own.as_ref();
                let values = own.map(|own| own.values().clone()).unwrap_or_default();
                (look, values, target.uses)
            }
        };
        let own = Own::new(look.put_on(values))?;
        Stack::with_own(definition, 1, uses, Some(own))
    }
}

impl Look {
    fn of(definition: &Definition) -> Option<Self> {
        Some(Self {
            name: definition.name.as_str().into(),
            setup: definition.setup_id,
            clothing: definition.clothing_id?,
            base_palette: definition.base_palette,
            palette: definition.palette_template.unwrap_or(0),
            shade: definition.shade.unwrap_or(0.0),
            icon: definition.icon,
        })
    }

    /// The one that a kit took off armor. One that wasn't made that way has none.
    fn taken(appearance: &Stack) -> Option<Self> {
        let values = appearance.own.as_ref()?.values();
        Some(Self {
            name: values.name.clone()?,
            setup: values.setup?,
            clothing: values.clothing?,
            base_palette: values.base_palette,
            palette: values.palette?,
            shade: values.shade?,
            icon: values.icon?,
        })
    }

    /// What was written about the other look goes away.
    fn put_on(&self, values: Values) -> Values {
        Values {
            name: Some(self.name.clone()),
            setup: Some(self.setup),
            clothing: Some(self.clothing),
            base_palette: self.base_palette,
            palette: Some(self.palette),
            shade: Some(self.shade),
            icon: Some(self.icon),
            description: None,
            ..values
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::WORN;
    use crate::items::definitions::{CHAINMAIL_BREASTPLATE, by_class, temporary};

    fn known(class: u32) -> Arc<Definition> {
        by_class(temporary())[&class].clone()
    }

    fn item(class: u32, own: &str) -> Item {
        let own = (!own.is_empty()).then(|| Own::parse(&own.into()).unwrap());
        Item {
            id: class,
            stack: Stack::with_own(&known(class), 1, None, own).unwrap(),
            container: 0,
            place: 0,
        }
    }

    /// What becomes of the armor
    fn tailor(source: &Item, target: &Item) -> Option<Stack> {
        let tailoring = find(source, target)?.ok()?;
        let definition = known(tailoring.class(&target.stack));
        tailoring.apply(&target.stack, &definition)
    }

    #[test]
    fn all_that_can_be_tailored_covers_the_same_and_takes_dye() {
        for class in GIRTHS {
            let definition = known(class);
            assert_eq!(definition.coverage, known(CHAINMAIL_GIRTH).coverage);
            assert_eq!(definition.slots, known(CHAINMAIL_GIRTH).slots);
            assert!(crate::dyes::shows_dyeable(class));
            assert_eq!((definition.base_palette, definition.scale), (None, None));
            assert!(definition.clothing_id.is_some());
        }
    }

    #[test]
    fn some_things_do_not_go_together() {
        let [kit, chainmail] = [ARMOR_TAILORING_KIT, CHAINMAIL_GIRTH].map(|it| item(it, ""));
        let look = Item {
            stack: tailor(&kit, &chainmail).unwrap(),
            ..item(GIRTH_APPEARANCE, "")
        };
        let worn = Item {
            container: WORN,
            place: chainmail.stack.definition.slots.unwrap(),
            ..chainmail.clone()
        };
        let breastplate = item(CHAINMAIL_BREASTPLATE, "");
        for source in [&kit, &look] {
            assert!(matches!(find(source, &chainmail), Some(Ok(_))));
            for target in [&kit, &look, &worn, &breastplate] {
                assert_eq!(find(source, target), Some(Err(Unsuited)), "{target:?}");
            }
        }
        // Nobody took these off anything.
        let own = look.stack.own.clone().unwrap().text().to_string();
        let parts: Vec<_> = own.split(';').collect();
        assert_eq!(parts.len(), 6, "{own}");
        for missing in 0..parts.len() {
            let mut some = parts.clone();
            some.remove(missing);
            let incomplete = item(GIRTH_APPEARANCE, &some.join(";"));
            assert_eq!(
                find(&incomplete, &chainmail),
                Some(Err(Unsuited)),
                "{some:?}"
            );
        }
        let empty = item(GIRTH_APPEARANCE, "");
        assert_eq!(find(&empty, &chainmail), Some(Err(Unsuited)));
        assert_eq!(find(&chainmail, &kit), None);
    }

    /// Only an operator could make such classes.
    #[test]
    fn nothing_about_the_old_look_shows_through() {
        let class = |class, name: &str, base_palette| {
            Arc::new(Definition {
                plural: Some(format!("Many {name}")),
                description: Some(format!("The {name} of someone.")),
                base_palette,
                ..Arc::unwrap_or_clone(known(class))
            })
        };
        let girth = |definition: &Arc<Definition>| Item {
            stack: Stack::with_own(definition, 1, None, None).unwrap(),
            ..item(CHAINMAIL_GIRTH, "")
        };
        let kit = item(ARMOR_TAILORING_KIT, "");
        let between = class(GIRTH_APPEARANCE, "Look", Some(0x0400_0001));
        for (from, onto) in [(None, Some(0x0400_0002)), (Some(0x0400_0003), None)] {
            let source = girth(&class(STUDDED_LEATHER_GIRTH, "Leather", from));
            let target = class(CHAINMAIL_GIRTH, "Chainmail", onto);
            let taken = find(&kit, &source).unwrap().unwrap();
            let look = Item {
                stack: taken.apply(&source.stack, &between).unwrap(),
                ..item(GIRTH_APPEARANCE, "")
            };
            let armor = girth(&target);
            let put_on = find(&look, &armor).unwrap().unwrap();
            let tailored = put_on.apply(&armor.stack, &target).unwrap();
            for stack in [&look.stack, &tailored] {
                let definition = &stack.definition;
                assert_eq!(definition.base_palette, from);
                assert_eq!(definition.description, None);
                assert_eq!(definition.plural(), "Studded Leather Girths");
            }
        }
    }

    /// Only an operator could make such armor. Its look is that of color 0.
    #[test]
    fn armor_without_a_color_does_not_leave_the_other_one_there() {
        let mut plain = item(STUDDED_LEATHER_GIRTH, "");
        let definition = Arc::make_mut(&mut plain.stack.definition);
        (definition.palette_template, definition.shade) = (None, None);
        let look = Item {
            stack: tailor(&item(ARMOR_TAILORING_KIT, ""), &plain).unwrap(),
            ..item(GIRTH_APPEARANCE, "")
        };
        let target = item(CHAINMAIL_GIRTH, "palette=88;shade=0.5");
        let tailored = tailor(&look, &target).unwrap().definition;
        let color = (tailored.palette_template, tailored.shade);
        assert_eq!(color, (Some(0), Some(0.0)));
    }
}
