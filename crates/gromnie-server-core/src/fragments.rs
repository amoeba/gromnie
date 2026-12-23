//! Puts messages back together from the fragments they arrive in.

use std::collections::VecDeque;

use asheron_rs::types::BlobFragments;

use crate::protocol::MAX_FRAGMENT_DATA_SIZE;

/// Limits on what a client can make the server hold. The longest message in
/// the retail captures we've checked took 8 fragments.
const MAX_FRAGMENTS_PER_MESSAGE: u16 = 64;
const MAX_PENDING_MESSAGES: usize = 16;

/// A message that's still missing fragments.
struct PendingMessage {
    key: (u32, u32, u16),
    fragments: Vec<Option<Vec<u8>>>,
}

/// Fragments can arrive in any order and more than once.
#[derive(Default)]
pub(crate) struct FragmentAssembler {
    pending: VecDeque<PendingMessage>,
}

impl FragmentAssembler {
    /// Returns the message's data if `fragment` was the last one missing.
    ///
    /// The oldest incomplete message is dropped when there are too many.
    pub(crate) fn add(&mut self, fragment: BlobFragments) -> Option<Vec<u8>> {
        if fragment.index >= fragment.count
            || fragment.count > MAX_FRAGMENTS_PER_MESSAGE
            || fragment.data.len() > MAX_FRAGMENT_DATA_SIZE
        {
            return None;
        }
        if fragment.count == 1 {
            return Some(fragment.data);
        }

        let key = (fragment.sequence, fragment.id, fragment.count);
        let position = match self.pending.iter().position(|m| m.key == key) {
            Some(position) => position,
            None => {
                if self.pending.len() == MAX_PENDING_MESSAGES {
                    self.pending.pop_front();
                }
                self.pending.push_back(PendingMessage {
                    key,
                    fragments: vec![None; fragment.count as usize],
                });
                self.pending.len() - 1
            }
        };
        let fragments = &mut self.pending[position].fragments;
        fragments[fragment.index as usize] = Some(fragment.data);
        if fragments.iter().any(Option::is_none) {
            return None;
        }
        let message = self.pending.remove(position)?;
        Some(message.fragments.into_iter().flatten().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::enums::GameMessageGroup;

    fn fragment(sequence: u32, count: u16, index: u16, data: &[u8]) -> BlobFragments {
        BlobFragments {
            sequence,
            id: 0,
            count,
            size: 16 + data.len() as u16,
            index,
            group: GameMessageGroup::Weenie,
            data: data.to_vec(),
        }
    }

    #[test]
    fn keeps_interleaved_messages_apart() {
        let mut assembler = FragmentAssembler::default();
        assert_eq!(assembler.add(fragment(1, 2, 1, b"b")), None);
        assert_eq!(assembler.add(fragment(2, 2, 0, b"c")), None);
        assert_eq!(assembler.add(fragment(1, 2, 0, b"a")), Some(b"ab".into()));
        assert_eq!(assembler.add(fragment(2, 2, 1, b"d")), Some(b"cd".into()));
        assert!(assembler.pending.is_empty());
    }

    #[test]
    fn rejects_impossible_fragments() {
        let mut assembler = FragmentAssembler::default();
        assert_eq!(assembler.add(fragment(1, 0, 0, b"a")), None);
        assert_eq!(assembler.add(fragment(1, 2, 2, b"a")), None);
        assert_eq!(assembler.add(fragment(1, u16::MAX, 0, b"a")), None);
        assert_eq!(assembler.add(fragment(1, 2, 0, &[0; 449])), None);
        assert!(assembler.pending.is_empty());
    }

    #[test]
    fn drops_the_oldest_message_when_too_many_are_incomplete() {
        let mut assembler = FragmentAssembler::default();
        for sequence in 0..=MAX_PENDING_MESSAGES as u32 {
            assert_eq!(assembler.add(fragment(sequence, 2, 0, b"a")), None);
        }
        assert_eq!(assembler.pending.len(), MAX_PENDING_MESSAGES);
        assert_eq!(assembler.add(fragment(1, 2, 1, b"b")), Some(b"ab".into()));
        assert_eq!(assembler.add(fragment(0, 2, 1, b"b")), None);
    }
}
