//! Fixed-size slot allocator over a bitmap (pure, host-testable): hands out the lowest free index.
#![allow(dead_code)]

pub const WORDS: usize = 64;
pub const CAPACITY: usize = WORDS * 64;

pub struct SlotMap {
    bits: [u64; WORDS],
    used: usize,
    limit: usize,
}

impl SlotMap {
    /// `limit` slots (≤ `CAPACITY`) are available.
    pub const fn new(limit: usize) -> SlotMap {
        SlotMap { bits: [0; WORDS], used: 0, limit: if limit > CAPACITY { CAPACITY } else { limit } }
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn alloc(&mut self) -> Option<usize> {
        for (word_index, word) in self.bits.iter_mut().enumerate() {
            if *word != u64::MAX {
                let bit = (!*word).trailing_zeros() as usize;
                let slot = word_index * 64 + bit;
                if slot >= self.limit {
                    return None;
                }
                *word |= 1 << bit;
                self.used += 1;
                return Some(slot);
            }
        }
        None
    }

    /// `false` for a slot that is out of range or not allocated (double free).
    pub fn free(&mut self, slot: usize) -> bool {
        if slot >= self.limit || self.bits[slot / 64] >> (slot % 64) & 1 == 0 {
            return false;
        }
        self.bits[slot / 64] &= !(1 << (slot % 64));
        self.used -= 1;
        true
    }

    pub fn is_allocated(&self, slot: usize) -> bool {
        slot < self.limit && self.bits[slot / 64] >> (slot % 64) & 1 == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowest_first_reuse_limit_and_double_free() {
        let mut map = SlotMap::new(130);
        let all: Vec<usize> = (0..130).map(|_| map.alloc().unwrap()).collect();
        assert_eq!(all, (0..130).collect::<Vec<_>>());
        assert_eq!(map.alloc(), None, "the limit is enforced even inside a word");
        assert_eq!(map.used(), 130);
        assert!(map.free(64) && !map.free(64), "double free is refused");
        assert!(map.free(3) && !map.free(130) && !map.free(1 << 20));
        assert_eq!(map.alloc(), Some(3), "lowest free index first");
        assert_eq!(map.alloc(), Some(64));
        assert_eq!(map.alloc(), None);
        assert!(map.is_allocated(0) && !map.is_allocated(130));
        let mut full = SlotMap::new(CAPACITY + 99);
        assert_eq!((0..CAPACITY).filter_map(|_| full.alloc()).count(), CAPACITY);
        assert_eq!(full.alloc(), None);
    }

    #[test]
    fn model_fuzz() {
        let mut state = 0x1234_5678_9abc_def1u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut map = SlotMap::new(300);
        let mut model = vec![false; 300];
        for _ in 0..20_000 {
            if next() % 2 == 0 {
                let expected = model.iter().position(|&u| !u);
                assert_eq!(map.alloc(), expected);
                if let Some(slot) = expected {
                    model[slot] = true;
                }
            } else {
                let slot = (next() % 310) as usize;
                assert_eq!(map.free(slot), slot < 300 && model[slot]);
                if slot < 300 {
                    model[slot] = false;
                }
            }
            assert_eq!(map.used(), model.iter().filter(|&&u| u).count());
        }
    }
}
