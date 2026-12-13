//! Copies kept for another use.
//!
//! Making a copy is the dear part of showing the other game's crowd: the model is
//! loaded and the entity made by a task over several frames, a few at a time, and one
//! no longer heard of was deleted. The game has no way to give a ped or a vehicle
//! another model, but traffic and people repeat: a copy no longer needed is parked here
//! (hidden, frozen, out of the way) and the next entry of the same model takes it, there
//! at once. A vehicle is parked with the ped at its wheel.
//!
//! This is the bookkeeping; parking and deleting are the game's side (`game.rs`).

/// The most copies kept (the oldest goes when another comes).
pub const POOL_MAX: usize = 32;
/// A copy nobody took for this long is let go.
pub const POOL_KEEP_MS: u64 = 45_000;

/// A parked copy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rest<E> {
    pub vehicle: bool,
    pub model: u64,
    pub entity: E,
    /// The ped at a vehicle's wheel: its model and itself.
    pub driver: Option<(u64, E)>,
    pub since_ms: u64,
}

#[derive(Debug)]
pub struct Pool<E> {
    rests: Vec<Rest<E>>,
    /// Copies taken again, and those let go unused.
    pub reused: u64,
    pub dropped: u64,
}

impl<E> Default for Pool<E> {
    fn default() -> Self {
        Self {
            rests: Vec::new(),
            reused: 0,
            dropped: 0,
        }
    }
}

impl<E: Copy> Pool<E> {
    /// Parks a copy; the one that has to go for it (to delete), if the pool is full.
    pub fn put(&mut self, rest: Rest<E>) -> Option<Rest<E>> {
        self.rests.push(rest);
        (self.rests.len() > POOL_MAX).then(|| {
            self.dropped += 1;
            self.rests.remove(0)
        })
    }

    /// A parked vehicle of `model` with a ped of `driver_model` at its wheel.
    pub fn take_driven(&mut self, model: u64, driver_model: u64) -> Option<Rest<E>> {
        let at = self.rests.iter().rposition(|r| {
            r.vehicle && r.model == model && r.driver.is_some_and(|(m, _)| m == driver_model)
        })?;
        self.reused += 1;
        Some(self.rests.remove(at))
    }

    /// Whether a copy of `model` is parked (taking it is cheap: no create).
    pub fn has(&self, vehicle: bool, model: u64) -> bool {
        self.rests
            .iter()
            .any(|r| r.vehicle == vehicle && r.model == model)
    }

    /// A parked copy of `model`: one without a driver first, the newest of those.
    pub fn take(&mut self, vehicle: bool, model: u64) -> Option<Rest<E>> {
        let fits = |r: &Rest<E>| r.vehicle == vehicle && r.model == model;
        let at = self
            .rests
            .iter()
            .rposition(|r| fits(r) && r.driver.is_none())
            .or_else(|| self.rests.iter().rposition(fits))?;
        self.reused += 1;
        Some(self.rests.remove(at))
    }

    /// Those parked longer than [`POOL_KEEP_MS`] (to delete).
    pub fn expire(&mut self, now_ms: u64) -> Vec<Rest<E>> {
        let (gone, kept): (Vec<_>, Vec<_>) = self
            .rests
            .drain(..)
            .partition(|r| now_ms.saturating_sub(r.since_ms) > POOL_KEEP_MS);
        self.rests = kept;
        self.dropped += gone.len() as u64;
        gone
    }

    /// All of them (to delete).
    pub fn drain(&mut self) -> Vec<Rest<E>> {
        self.dropped += self.rests.len() as u64;
        std::mem::take(&mut self.rests)
    }

    /// Every entity parked, drivers too.
    pub fn entities(&self) -> impl Iterator<Item = E> + '_ {
        self.rests
            .iter()
            .flat_map(|r| std::iter::once(r.entity).chain(r.driver.map(|(_, e)| e)))
    }

    pub fn len(&self) -> usize {
        self.rests.len()
    }

    /// Whether one more can be parked without another going for it.
    pub fn has_room(&self) -> bool {
        self.rests.len() < POOL_MAX
    }

    pub fn is_empty(&self) -> bool {
        self.rests.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(
        vehicle: bool,
        model: u64,
        entity: u32,
        driver: Option<(u64, u32)>,
        since_ms: u64,
    ) -> Rest<u32> {
        Rest {
            vehicle,
            model,
            entity,
            driver,
            since_ms,
        }
    }

    #[test]
    fn a_copy_is_taken_by_the_next_of_its_model_and_kind() {
        let mut pool = Pool::default();
        assert_eq!(pool.put(rest(false, 7, 1, None, 0)), None);
        assert_eq!(pool.put(rest(true, 7, 2, None, 0)), None);
        assert_eq!(pool.put(rest(false, 7, 3, None, 10)), None);
        assert_eq!(pool.take(false, 8), None);
        // The newest of the model; a vehicle of the same model number is another thing.
        assert_eq!(pool.take(false, 7).map(|r| r.entity), Some(3));
        assert_eq!(pool.take(true, 7).map(|r| r.entity), Some(2));
        assert_eq!(pool.take(false, 7).map(|r| r.entity), Some(1));
        assert_eq!(pool.take(false, 7), None);
        assert_eq!((pool.reused, pool.len()), (3, 0));
    }

    #[test]
    fn a_vehicle_keeps_its_driver_for_an_entry_with_the_same_one() {
        let mut pool = Pool::default();
        pool.put(rest(true, 5, 1, Some((40, 11)), 0));
        pool.put(rest(true, 5, 2, None, 0));
        pool.put(rest(true, 5, 3, Some((41, 13)), 0));
        assert_eq!(pool.take_driven(5, 42), None);
        assert_eq!(
            pool.take_driven(5, 40).map(|r| (r.entity, r.driver)),
            Some((1, Some((40, 11))))
        );
        // Any of the model: the one without a driver first.
        assert_eq!(pool.take(true, 5).map(|r| r.entity), Some(2));
        assert_eq!(
            pool.take(true, 5).map(|r| (r.entity, r.driver)),
            Some((3, Some((41, 13))))
        );
        assert_eq!(pool.entities().count(), 0);
    }

    #[test]
    fn the_oldest_goes_when_it_is_full_and_the_unused_after_a_while() {
        let mut pool = Pool::default();
        for i in 0..POOL_MAX as u32 {
            assert_eq!(pool.put(rest(false, 1, i, None, u64::from(i))), None);
        }
        assert_eq!(
            pool.put(rest(true, 2, 99, Some((3, 100)), 40_000))
                .map(|r| r.entity),
            Some(0)
        );
        assert_eq!(pool.entities().count(), POOL_MAX + 1);
        let gone = pool.expire(POOL_KEEP_MS + 10);
        assert_eq!(gone.len(), 9); // those parked at 1..=9
        assert_eq!(pool.len(), POOL_MAX - 9);
        assert_eq!(pool.drain().len(), POOL_MAX - 9);
        assert!(pool.is_empty());
        assert_eq!(pool.dropped, 1 + 9 + (POOL_MAX as u64 - 9));
    }
}
