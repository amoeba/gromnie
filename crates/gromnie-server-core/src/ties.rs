//! What a character is tied to by spells: a lifestone and portals.
//!
//! This isn't where they come back after dying, which is the last lifestone that they used.
//!
//! TODO: Only the lifestone is used so far. The rest is here for the spells that tie someone to
//! portals and take them there, so that the database doesn't have to change again.

/// The ties of a character.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ties {
    /// The object's ID, for Lifestone Recall.
    pub lifestone: Option<u32>,
    /// The classes of two portals, as in ACE: for Primary and Secondary Portal Recall.
    pub portals: [Option<u32>; 2],
    /// The class of the portal that they went through last, for Portal Recall.
    pub last_portal: Option<u32>,
}

impl Ties {
    /// For the store. 0 is for none: no fixture has such an ID, and no portal such a class.
    pub fn to_text(self) -> String {
        let [first, second] = self.portals;
        [self.lifestone, first, second, self.last_portal]
            .map(|it| it.unwrap_or_default().to_string())
            .join(" ")
    }

    /// `None` if there can't be such ties.
    pub fn from_text(text: &str) -> Option<Self> {
        let numbers: Result<Vec<u32>, _> = text.split(' ').map(str::parse).collect();
        let numbers: [u32; 4] = numbers.ok()?.try_into().ok()?;
        let [lifestone, first, second, last_portal] =
            numbers.map(|number| Some(number).filter(|it| *it != 0));
        Some(Self {
            lifestone,
            portals: [first, second],
            last_portal,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_can_be_stored() {
        let ties = Ties {
            lifestone: Some(0x7A9B_404F),
            portals: [None, Some(4937)],
            last_portal: Some(6827),
        };
        assert_eq!(ties.to_text(), "2056994895 0 4937 6827");
        for ties in [ties, Ties::default()] {
            assert_eq!(Ties::from_text(&ties.to_text()), Some(ties));
        }
        for text in ["", "1 2 3", "1 2 3 4 5", "1 2 3 -4", "a b c d", "1  2 3"] {
            assert_eq!(Ties::from_text(text), None, "{text:?}");
        }
    }
}
