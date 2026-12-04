//! ASID allocator (8-bit ASIDs, generation scheme). Pure: no hardware access, testable on the host.
//!
//! ASID 0 is reserved (kernel / empty TTBR0). An address space keeps an `Asid { value, generation }`; it is valid only
//! while its generation equals the allocator's. When the 255 values of a generation are used up the generation is
//! bumped, every older ASID becomes invalid at once, and the caller must flush the whole TLB (`flush = true`) before
//! the new ASID is installed. Two address spaces of the *current* generation never share a value.

pub const MAX_ASID: u16 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asid {
    pub value: u8,
    pub generation: u64,
}

#[derive(Debug)]
pub struct AsidAllocator {
    generation: u64,
    next: u16,
}

impl AsidAllocator {
    pub const fn new() -> Self {
        // Generation 1: a zero-initialised `Asid { generation: 0 }` is never valid.
        AsidAllocator { generation: 1, next: 1 }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_current(&self, asid: Asid) -> bool {
        asid.generation == self.generation && asid.value != 0
    }

    /// Return a valid ASID for an address space holding `current` (if any) and whether the TLB must be flushed first.
    pub fn assign(&mut self, current: Option<Asid>) -> (Asid, bool) {
        if let Some(asid) = current {
            if self.is_current(asid) {
                return (asid, false);
            }
        }
        let mut flush = false;
        if self.next > MAX_ASID {
            self.generation += 1;
            self.next = 1;
            flush = true;
        }
        let asid = Asid { value: self.next as u8, generation: self.generation };
        self.next += 1;
        (asid, flush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_unique_within_a_generation_and_zero_is_never_issued() {
        let mut allocator = AsidAllocator::new();
        let mut seen = [false; 256];
        for _ in 0..MAX_ASID {
            let (asid, flush) = allocator.assign(None);
            assert!(!flush);
            assert_ne!(asid.value, 0);
            assert!(!seen[asid.value as usize], "duplicate ASID {}", asid.value);
            seen[asid.value as usize] = true;
        }
    }

    #[test]
    fn rollover_bumps_the_generation_flushes_and_invalidates_old_asids() {
        let mut allocator = AsidAllocator::new();
        let (first, _) = allocator.assign(None);
        for _ in 1..MAX_ASID {
            allocator.assign(None);
        }
        assert!(allocator.is_current(first));
        let (fresh, flush) = allocator.assign(None);
        assert!(flush, "rollover must request a TLB flush");
        assert_eq!(fresh.generation, first.generation + 1);
        assert_eq!(fresh.value, 1);
        assert!(!allocator.is_current(first), "an old-generation ASID is dead after the rollover");
        // The owner of the dead ASID gets a new one, never its stale value reused as valid.
        let (renewed, flush) = allocator.assign(Some(first));
        assert!(!flush);
        assert!(allocator.is_current(renewed) && renewed != first);
    }

    #[test]
    fn a_current_asid_is_kept_and_a_zero_generation_asid_is_never_valid() {
        let mut allocator = AsidAllocator::new();
        let (asid, _) = allocator.assign(None);
        assert_eq!(allocator.assign(Some(asid)), (asid, false));
        assert!(!allocator.is_current(Asid { value: 5, generation: 0 }));
        assert!(!allocator.is_current(Asid { value: 0, generation: allocator.generation() }));
    }

    #[test]
    fn fuzz_against_a_model_of_live_asids() {
        let mut allocator = AsidAllocator::new();
        let mut owners: [Option<Asid>; 40] = [None; 40];
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut flushes = 0;
        for _ in 0..20_000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let who = (state >> 33) as usize % owners.len();
            // One step in four the owner is a brand-new address space (the old one exited): that is what burns ASIDs.
            if (state >> 20) & 3 == 0 {
                owners[who] = None;
            }
            let (asid, flush) = allocator.assign(owners[who]);
            flushes += flush as usize;
            owners[who] = Some(asid);
            // Invariant: among owners holding a current ASID, values are pairwise distinct.
            let live: Vec<u8> = owners.iter().flatten().filter(|a| allocator.is_current(**a)).map(|a| a.value).collect();
            let mut sorted = live.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), live.len(), "two live address spaces share an ASID");
        }
        assert!(flushes > 0, "the fuzz must exercise rollover");
    }
}
