//! `Organisms`: the organisms of one tile, stored struct-of-arrays and always sorted by
//! ascending `EntityId` (design doc sections 4.1 and 4.7).
//!
//! Array order is the canonical iteration order, so it never depends on the order in which
//! births, deaths or migrants happened. `commit` is the only way rows are added or removed.

use crate::Fx;
use crate::canon::{CanonError, Reader, Writer};
use crate::index::idx;

/// One organism as a row: the input form for births and migrants, and what `get` returns.
///
/// This is the design doc's `Organism` without `tier`, `cluster` and neural state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Organism {
    /// `EntityId`: unique in the world, never reused, and the sort key.
    pub id: u64,
    /// `GenotypeId`.
    pub genotype: u32,
    /// The tick the organism was born.
    pub birth_tick: u64,
    /// X position in patch units, from 0 up to the patch side.
    pub x: Fx,
    /// Y position in patch units, from 0 up to the patch side.
    pub y: Fx,
    /// Direction of travel, as a fraction of a full turn (65536 is one turn).
    pub heading: u16,
    /// Stored energy.
    pub energy: Fx,
    /// Stored carbon.
    pub c: Fx,
    /// Stored nitrogen.
    pub n: Fx,
    /// Stored phosphorus.
    pub p: Fx,
}

/// Parallel columns, one entry per organism, in strictly ascending `id` order.
///
/// Capacity is fixed at construction and never grows, so a tick allocates nothing.
#[derive(Debug)]
pub struct Organisms {
    capacity: u32,
    /// Commits so far. A `SpatialGrid` records it at `rebuild` to detect stale queries.
    generation: u64,
    id: Vec<u64>,
    genotype: Vec<u32>,
    birth_tick: Vec<u64>,
    x: Vec<Fx>,
    y: Vec<Fx>,
    heading: Vec<u16>,
    energy: Vec<Fx>,
    c: Vec<Fx>,
    n: Vec<Fx>,
    p: Vec<Fx>,
}

impl Organisms {
    /// Empty storage with room for `capacity` organisms.
    #[must_use]
    pub fn with_capacity(capacity: u32) -> Self {
        let cap = idx(capacity);
        Self {
            capacity,
            generation: 0,
            id: Vec::with_capacity(cap),
            genotype: Vec::with_capacity(cap),
            birth_tick: Vec::with_capacity(cap),
            x: Vec::with_capacity(cap),
            y: Vec::with_capacity(cap),
            heading: Vec::with_capacity(cap),
            energy: Vec::with_capacity(cap),
            c: Vec::with_capacity(cap),
            n: Vec::with_capacity(cap),
            p: Vec::with_capacity(cap),
        }
    }

    /// Number of organisms.
    #[allow(
        clippy::missing_panics_doc,
        reason = "cannot panic: commit never grows the columns past the u32 capacity"
    )]
    #[must_use]
    pub fn len(&self) -> u32 {
        u32::try_from(self.id.len()).expect("length is at most the u32 capacity")
    }

    /// True when there are no organisms.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    /// How many times `commit` has run. Any commit can move rows, so a `SpatialGrid`
    /// built at an earlier generation no longer matches these arrays.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Ids in storage order, strictly ascending.
    #[must_use]
    pub fn ids(&self) -> &[u64] {
        &self.id
    }

    /// X positions in storage order.
    #[must_use]
    pub fn xs(&self) -> &[Fx] {
        &self.x
    }

    /// Y positions in storage order.
    #[must_use]
    pub fn ys(&self) -> &[Fx] {
        &self.y
    }

    /// The organism at `index`.
    ///
    /// # Panics
    /// If `index` is not below `len()`.
    #[must_use]
    pub fn get(&self, index: u32) -> Organism {
        let i = idx(index);
        Organism {
            id: self.id[i],
            genotype: self.genotype[i],
            birth_tick: self.birth_tick[i],
            x: self.x[i],
            y: self.y[i],
            heading: self.heading[i],
            energy: self.energy[i],
            c: self.c[i],
            n: self.n[i],
            p: self.p[i],
        }
    }

    /// The most organisms this storage can hold.
    #[must_use]
    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    /// Replaces the energy and element stores of the organism at `index`. Ids, order and
    /// positions do not change, so a `SpatialGrid` built before the call still matches.
    ///
    /// # Panics
    /// If `index` is not below `len()`.
    pub fn set_stores(&mut self, index: u32, energy: Fx, c: Fx, n: Fx, p: Fx) {
        let i = idx(index);
        self.energy[i] = energy;
        self.c[i] = c;
        self.n[i] = n;
        self.p[i] = p;
    }

    fn set_row(&mut self, index: u32, o: &Organism) {
        let i = idx(index);
        self.id[i] = o.id;
        self.genotype[i] = o.genotype;
        self.birth_tick[i] = o.birth_tick;
        self.x[i] = o.x;
        self.y[i] = o.y;
        self.heading[i] = o.heading;
        self.energy[i] = o.energy;
        self.c[i] = o.c;
        self.n[i] = o.n;
        self.p[i] = o.p;
    }

    fn move_row(&mut self, from: u32, to: u32) {
        let (f, t) = (idx(from), idx(to));
        self.id[t] = self.id[f];
        self.genotype[t] = self.genotype[f];
        self.birth_tick[t] = self.birth_tick[f];
        self.x[t] = self.x[f];
        self.y[t] = self.y[f];
        self.heading[t] = self.heading[f];
        self.energy[t] = self.energy[f];
        self.c[t] = self.c[f];
        self.n[t] = self.n[f];
        self.p[t] = self.p[f];
    }

    /// Truncates or zero-extends every column. Never past `capacity`, so it never allocates.
    fn resize(&mut self, len: u32) {
        let len = idx(len);
        self.id.resize(len, 0);
        self.genotype.resize(len, 0);
        self.birth_tick.resize(len, 0);
        self.x.resize(len, Fx::ZERO);
        self.y.resize(len, Fx::ZERO);
        self.heading.resize(len, 0);
        self.energy.resize(len, Fx::ZERO);
        self.c.resize(len, Fx::ZERO);
        self.n.resize(len, Fx::ZERO);
        self.p.resize(len, Fx::ZERO);
    }

    /// The lifecycle step: removes the organisms at the `dead` indices, then merges `births`
    /// (newborns or arriving migrants) into id order.
    ///
    /// `dead` holds indices into the current arrays, strictly ascending. `births` is strictly
    /// ascending by id. Both run in one linear pass each, with no sort and no allocation.
    ///
    /// # Panics
    /// If `dead` is not strictly ascending or names an index past the end, if `births` is not
    /// strictly ascending by id, if the result would exceed the capacity, or if a birth's id
    /// equals a surviving organism's. Every check runs before anything changes, so a panic
    /// leaves the storage as it was.
    pub fn commit(&mut self, dead: &[u32], births: &[Organism]) {
        let len = self.len();
        assert!(
            dead.windows(2).all(|w| w[0] < w[1]),
            "dead indices must be strictly ascending"
        );
        assert!(
            dead.last().is_none_or(|d| *d < len),
            "dead index is out of range"
        );
        assert!(
            births.windows(2).all(|w| w[0].id < w[1].id),
            "births must be strictly ascending by id"
        );
        let dead_count = u32::try_from(dead.len()).expect("distinct indices below a u32 length");
        let live = len - dead_count;
        let room = self.capacity - live;
        let birth_count = u32::try_from(births.len())
            .ok()
            .filter(|b| *b <= room)
            .expect("organism capacity exceeded");
        let new_len = live + birth_count;

        // Read-only merge scan of survivors against births: one linear pass, only when
        // there are births, so a duplicate id is caught before any row moves.
        if !births.is_empty() {
            let mut births = births.iter().map(|b| b.id).peekable();
            let mut dead = dead.iter().peekable();
            for index in 0..len {
                if dead.next_if_eq(&&index).is_some() {
                    continue;
                }
                let id = self.id[idx(index)];
                while births.next_if(|b| *b < id).is_some() {}
                assert!(births.peek() != Some(&id), "duplicate organism id");
            }
        }

        // Stable compaction: each survivor slides down over the dead rows before it.
        if let Some(first) = dead.first() {
            let mut to = *first;
            let mut dead = dead.iter().peekable();
            for from in *first..len {
                if dead.next_if_eq(&&from).is_none() {
                    self.move_row(from, to);
                    to += 1;
                }
            }
        }
        self.resize(new_len);

        // Merge from the back. `to - from` is the number of births still to place, so a
        // survivor is never overwritten before it has moved, and each moves at most once.
        let (mut from, mut to) = (live, new_len);
        for birth in births.iter().rev() {
            while from > 0 && self.id[idx(from - 1)] > birth.id {
                from -= 1;
                to -= 1;
                self.move_row(from, to);
            }
            to -= 1;
            self.set_row(to, birth);
        }
        self.generation += 1;
    }
}

/// Bytes of one encoded organism: the fields of [`Organism`], in declared order.
const ROW_BYTES: u32 = 46;

impl Organisms {
    /// Appends the canonical encoding: a `u32` organism count, then every organism in
    /// storage order as the fields of [`Organism`] in declared order, little-endian and
    /// with no padding.
    ///
    /// The capacity and the commit count are not written. The capacity is configuration,
    /// supplied again to [`Organisms::decode`]; the commit count only guards a
    /// `SpatialGrid` against stale queries.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u32(self.len());
        for index in 0..self.len() {
            let o = self.get(index);
            w.u64(o.id);
            w.u32(o.genotype);
            w.u64(o.birth_tick);
            w.i32(o.x.to_raw());
            w.i32(o.y.to_raw());
            w.u16(o.heading);
            w.i32(o.energy.to_raw());
            w.i32(o.c.to_raw());
            w.i32(o.n.to_raw());
            w.i32(o.p.to_raw());
        }
    }

    /// Reads the canonical encoding into storage with room for `capacity` organisms.
    /// Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short, holds more than `capacity` organisms, or its ids are not
    /// strictly ascending.
    pub fn decode(r: &mut Reader<'_>, capacity: u32) -> Result<Self, CanonError> {
        // Checked against the remaining bytes and the capacity before anything is sized.
        let count = r.count(ROW_BYTES)?;
        if count > capacity {
            return Err(CanonError::Capacity);
        }
        let mut organisms = Self::with_capacity(capacity);
        organisms.resize(count);
        for index in 0..count {
            let row = Organism {
                id: r.u64()?,
                genotype: r.u32()?,
                birth_tick: r.u64()?,
                x: Fx::from_raw(r.i32()?),
                y: Fx::from_raw(r.i32()?),
                heading: r.u16()?,
                energy: Fx::from_raw(r.i32()?),
                c: Fx::from_raw(r.i32()?),
                n: Fx::from_raw(r.i32()?),
                p: Fx::from_raw(r.i32()?),
            };
            organisms.set_row(index, &row);
        }
        if !organisms.id.windows(2).all(|w| w[0] < w[1]) {
            return Err(CanonError::OrganismIds);
        }
        Ok(organisms)
    }
}
