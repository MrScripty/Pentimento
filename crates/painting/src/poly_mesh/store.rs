//! Arrays in pages that copies share.
//!
//! A mesh of millions of faces is kept once for every step that can be undone, and
//! again for the preview of a running tool. Its arrays are therefore cut into pages.
//! A copy costs one pointer, and a change copies only the pages it writes to.

use crate::threads;
use std::ops::Range;
use std::sync::Arc;

const BITS: u32 = 12;
/// Elements of a page.
pub(crate) const PAGE: usize = 1 << BITS;

/// An element with a value that stands for nothing, for places that are not in use.
pub(crate) trait Blank: Copy + Send + Sync {
    const BLANK: Self;
}
impl Blank for u32 {
    const BLANK: Self = u32::MAX;
}
impl Blank for u64 {
    const BLANK: Self = 0;
}
impl Blank for [u32; 2] {
    const BLANK: Self = [u32::MAX; 2];
}
impl Blank for glam::Vec3 {
    const BLANK: Self = Self::NAN;
}

/// A page lies in a block of its own, unless a run of elements is longer than a page.
/// Then several pages share the block, and `base` is the place of this one in it.
#[derive(Clone, Debug)]
struct Page<T> {
    block: Arc<[T]>,
    base: usize,
}

impl<T: Blank> Page<T> {
    fn new(block: Arc<[T]>) -> Self {
        Self { block, base: 0 }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Paged<T> {
    pages: Arc<Vec<Page<T>>>,
    len: usize,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self {
            pages: Arc::default(),
            len: 0,
        }
    }
}

impl<T: Blank> std::ops::Index<u32> for Paged<T> {
    type Output = T;
    #[inline]
    fn index(&self, i: u32) -> &T {
        let page = &self.pages[(i >> BITS) as usize];
        &page.block[page.base + (i as usize & (PAGE - 1))]
    }
}

impl<T: Blank> Paged<T> {
    /// Make `len` elements, page by page. `fill` appends the elements of a range.
    pub fn build(len: usize, fill: impl Fn(Range<usize>, &mut Vec<T>) + Sync) -> Self {
        let page = |page: usize| {
            let range = page * PAGE..len.min((page + 1) * PAGE);
            let mut values = Vec::with_capacity(range.len());
            fill(range.clone(), &mut values);
            assert_eq!(values.len(), range.len());
            Page::new(values.into())
        };
        let threads = threads::for_work(len, 16 * PAGE);
        let pages = threads::in_order(threads, len.div_ceil(PAGE), page);
        Self {
            pages: Arc::new(pages),
            len,
        }
    }
    pub fn from_slice(values: &[T]) -> Self {
        Self::build(values.len(), |range, out| {
            out.extend_from_slice(&values[range]);
        })
    }
    /// From elements of which most are blank. Pages without others share their memory.
    pub fn sparse(values: &[T]) -> Self
    where
        T: PartialEq,
    {
        let mut out = Self::filled(values.len(), T::BLANK);
        for (page, values) in values.chunks(PAGE).enumerate() {
            if values.iter().any(|value| *value != T::BLANK) {
                Arc::make_mut(&mut out.pages)[page] = Page::new(values.into());
            }
        }
        out
    }
    /// The same element everywhere, in one page of memory.
    pub fn filled(len: usize, value: T) -> Self {
        let size = if len < PAGE { len } else { PAGE };
        let page = Page::new(vec![value; size].into());
        Self {
            pages: Arc::new(vec![page; len.div_ceil(PAGE)]),
            len,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }
    /// The elements of each page with the number of the first.
    pub fn chunks(&self) -> impl Iterator<Item = (usize, &[T])> + Clone {
        (0..self.pages.len()).map(|page| (page * PAGE, self.page(page)))
    }
    fn page(&self, number: usize) -> &[T] {
        let page = &self.pages[number];
        let size = PAGE.min(self.len - number * PAGE);
        &page.block[page.base..page.base + size]
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> + Clone {
        self.chunks().flat_map(|(_, values)| values)
    }
    /// Elements that were written as one run.
    #[inline]
    pub fn run(&self, start: u32, len: u32) -> &[T] {
        if len == 0 {
            return &[];
        }
        let page = &self.pages[(start >> BITS) as usize];
        let from = page.base + (start as usize & (PAGE - 1));
        &page.block[from..from + len as usize]
    }

    /// Change the block of a page, which is copied first if others see it.
    fn edit(&mut self, page: usize, work: impl FnOnce(&mut [T])) {
        let pages = Arc::make_mut(&mut self.pages);
        let size = pages[page].block.len();
        if size <= PAGE {
            return work(Arc::make_mut(&mut pages[page].block));
        }
        let first = page - pages[page].base / PAGE;
        let own = &mut pages[first..first + size / PAGE];
        let mut block = own[0].block.clone();
        // Let go of it everywhere, or it would always look shared.
        for page in &mut *own {
            page.block = Arc::from([]);
        }
        work(Arc::make_mut(&mut block));
        for page in own {
            page.block = block.clone();
        }
    }
    /// Go over all elements. `work` tells whether it changed one; pages in which
    /// nothing changes stay shared.
    pub fn change(&mut self, mut work: impl FnMut(&mut T) -> bool) {
        let mut page = 0;
        while page < self.pages.len() {
            let own = &self.pages[page];
            let count = own.block.len().div_ceil(PAGE).max(1);
            let used = own.block.len().min(self.len - page * PAGE);
            let mut values = own.block[..used].to_vec();
            let changed = values.iter_mut().fold(false, |any, v| work(v) | any);
            if changed {
                self.edit(page, |block| block[..used].copy_from_slice(&values));
            }
            page += count;
        }
    }
    pub fn set(&mut self, i: u32, value: T) {
        let page = (i >> BITS) as usize;
        let place = self.pages[page].base + (i as usize & (PAGE - 1));
        self.edit(page, |block| block[place] = value);
    }
    /// Write over the beginning of a run.
    pub fn set_run(&mut self, start: u32, values: &[T]) {
        if values.is_empty() {
            return;
        }
        let page = (start >> BITS) as usize;
        let place = self.pages[page].base + (start as usize & (PAGE - 1));
        self.edit(page, |block| {
            block[place..place + values.len()].copy_from_slice(values);
        });
    }
    /// Make the last page at least this long.
    fn stretch(&mut self, size: usize) {
        let last = self.pages.last().expect("a page");
        if last.block.len() - last.base >= size {
            return;
        }
        // Growing by half each time keeps many small additions cheap.
        let size = size.max(last.block.len() * 3 / 2).clamp(16, PAGE);
        let mut block = Vec::with_capacity(size);
        block.extend_from_slice(&last.block);
        block.resize(size, T::BLANK);
        let pages = Arc::make_mut(&mut self.pages);
        *pages.last_mut().expect("a page") = Page::new(block.into());
    }
    fn add_page(&mut self, block: Vec<T>) {
        let count = block.len().div_ceil(PAGE).max(1);
        let block: Arc<[T]> = block.into();
        let pages = Arc::make_mut(&mut self.pages);
        pages.extend((0..count).map(|i| Page {
            block: block.clone(),
            base: i * PAGE,
        }));
    }
    /// Append elements wherever they fit.
    pub fn extend(&mut self, values: impl IntoIterator<Item = T>) {
        for value in values {
            let used = self.len % PAGE;
            if used == 0 {
                self.add_page(vec![value]);
            } else {
                self.stretch(used + 1);
                self.edit(self.len / PAGE, |block| {
                    let last = block.len().div_ceil(PAGE) - 1;
                    block[last * PAGE + used] = value;
                });
            }
            self.len += 1;
        }
    }
    /// Append blank elements up to a length.
    pub fn resize(&mut self, len: usize) {
        self.extend((self.len..len).map(|_| T::BLANK));
    }
    /// Append elements that stay side by side in memory. Returns the first number.
    pub fn push_run(&mut self, values: &[T]) -> u32 {
        let used = self.len % PAGE;
        if used == 0 || used + values.len() > PAGE {
            if used > 0 {
                self.stretch(PAGE);
            }
            self.len = self.len.next_multiple_of(PAGE);
            let mut block = values.to_vec();
            if block.len() > PAGE {
                block.resize(block.len().next_multiple_of(PAGE), T::BLANK);
            }
            self.add_page(block);
        } else {
            self.stretch(used + values.len());
            self.edit(self.len / PAGE, |block| {
                let last = block.len().div_ceil(PAGE) - 1;
                block[last * PAGE + used..][..values.len()].copy_from_slice(values);
            });
        }
        let start = self.len;
        self.len += values.len();
        start as u32
    }

    fn shares(&self, other: &Self, page: usize) -> bool {
        match (self.pages.get(page), other.pages.get(page)) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a.block, &b.block) && a.base == b.base,
            _ => false,
        }
    }
    /// Pages of this array that `other` does not share, as numbers of elements.
    pub fn apart<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = Range<usize>> + 'a {
        let same = Arc::ptr_eq(&self.pages, &other.pages) && self.len == other.len;
        let pages = if same { 0 } else { self.pages.len() };
        (0..pages)
            .filter(|page| {
                let end = ((page + 1) * PAGE).min(self.len);
                !(self.shares(other, *page) && end == ((page + 1) * PAGE).min(other.len))
            })
            .map(|page| page * PAGE..((page + 1) * PAGE).min(self.len))
    }
    /// Memory that this array does not share with `other`.
    pub fn bytes_beside(&self, other: Option<&Self>) -> usize {
        let own = match other {
            Some(other) => self.apart(other).map(|range| range.len()).sum(),
            None => self.len,
        };
        own * size_of::<T>()
    }
    /// Equal elements by a comparison of their choice. Shared pages need no look.
    pub fn same_by(&self, other: &Self, same: impl Fn(&T, &T) -> bool) -> bool {
        self.len == other.len
            && self.apart(other).all(|range| {
                let page = range.start / PAGE;
                let pairs = self.page(page).iter().zip(other.page(page));
                pairs.into_iter().all(|(a, b)| same(a, b))
            })
    }
}

impl<T: Blank + PartialEq> PartialEq for Paged<T> {
    fn eq(&self, other: &Self) -> bool {
        self.same_by(other, |a, b| a == b)
    }
}
impl<T: Blank + Eq> Eq for Paged<T> {}

/// Writes runs of elements one after the other, much faster than adding them to a
/// finished array.
pub(crate) struct Writer<T> {
    pages: Vec<Page<T>>,
    open: Vec<T>,
}

impl<T: Blank> Writer<T> {
    pub fn new() -> Self {
        Self {
            pages: Vec::new(),
            open: Vec::with_capacity(PAGE),
        }
    }
    /// Number of the next element, if it fits beside the last one.
    pub fn len(&self) -> usize {
        self.pages.len() * PAGE + self.open.len()
    }
    fn close(&mut self) {
        if !self.open.is_empty() {
            let mut block = std::mem::replace(&mut self.open, Vec::with_capacity(PAGE));
            block.resize(PAGE, T::BLANK);
            self.pages.push(Page::new(block.into()));
        }
    }
    /// Add all that another writer has. Returns what its numbers grow by.
    pub fn join(&mut self, other: Self) -> usize {
        self.close();
        let shift = self.len();
        self.pages.extend(other.pages);
        self.open = other.open;
        shift
    }
    /// Add a run and return the number of its first element.
    pub fn run(&mut self, values: &[T]) -> usize {
        if self.open.len() + values.len() > PAGE {
            self.close();
        }
        let start = self.len();
        if values.len() > PAGE {
            let mut block = values.to_vec();
            block.resize(block.len().next_multiple_of(PAGE), T::BLANK);
            let count = block.len() / PAGE;
            let block: Arc<[T]> = block.into();
            self.pages.extend((0..count).map(|i| Page {
                block: block.clone(),
                base: i * PAGE,
            }));
        } else {
            self.open.extend_from_slice(values);
            if self.open.len() == PAGE {
                self.close();
            }
        }
        start
    }
    pub fn finish(mut self) -> Paged<T> {
        let len = self.len();
        if !self.open.is_empty() {
            self.pages.push(Page::new(self.open.into()));
        }
        Paged {
            pages: Arc::new(self.pages),
            len,
        }
    }
}

/// Where a list lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub start: u32,
    pub len: u32,
}
impl Blank for Run {
    const BLANK: Self = Self { start: 0, len: 0 };
}

/// Many short lists of numbers.
#[derive(Clone, Debug, Default)]
pub(crate) struct Lists {
    heads: Paged<Run>,
    items: Paged<u32>,
}

impl Lists {
    #[inline]
    pub fn get(&self, i: u32) -> &[u32] {
        let run = self.heads[i];
        self.items.run(run.start, run.len)
    }
    /// Replace a list, at its place if it does not grow.
    pub fn set(&mut self, i: u32, list: &[u32]) {
        let mut run = self.heads[i];
        if list.len() as u32 <= run.len {
            self.items.set_run(run.start, list);
        } else {
            run.start = self.items.push_run(list);
        }
        run.len = list.len() as u32;
        self.heads.set(i, run);
    }
    pub fn resize(&mut self, len: usize) {
        self.heads.resize(len);
    }
    /// Items in use and thrown away.
    pub fn item_count(&self) -> usize {
        self.items.len()
    }
    pub fn bytes_beside(&self, other: Option<&Self>) -> usize {
        self.heads.bytes_beside(other.map(|o| &o.heads))
            + self.items.bytes_beside(other.map(|o| &o.items))
    }

    /// Build from parts that follow each other, each made by a thread of its own.
    pub fn from_parts(parts: Vec<ListWriter>) -> Self {
        let mut heads = Vec::with_capacity(parts.iter().map(|part| part.heads.len()).sum());
        let mut pages = Vec::new();
        let mut len = 0;
        let count = parts.len();
        for (i, mut part) in parts.into_iter().enumerate() {
            let shift = (pages.len() * PAGE) as u32;
            heads.extend(part.heads.into_iter().map(|run| Run {
                start: run.start + shift,
                ..run
            }));
            if i + 1 < count {
                part.items.close();
            }
            let items = part.items.finish();
            len = pages.len() * PAGE + items.len;
            pages.extend(Arc::unwrap_or_clone(items.pages));
        }
        Self {
            heads: Paged::from_slice(&heads),
            items: Paged {
                pages: Arc::new(pages),
                len,
            },
        }
    }
}

pub(crate) struct ListWriter {
    heads: Vec<Run>,
    items: Writer<u32>,
}

impl ListWriter {
    pub fn new(count: usize) -> Self {
        Self {
            heads: Vec::with_capacity(count),
            items: Writer::new(),
        }
    }
    pub fn list(&mut self, items: &[u32]) {
        self.heads.push(Run {
            start: self.items.run(items) as u32,
            len: items.len() as u32,
        });
    }
}

/// A set of numbers below a limit, as one bit for each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marks {
    words: Paged<u64>,
    limit: usize,
}

impl Default for Marks {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Marks {
    pub fn new(limit: usize) -> Self {
        Self {
            words: Paged::filled(limit.div_ceil(64), 0),
            limit,
        }
    }
    /// All numbers below a limit for which `on` is true.
    pub fn of(limit: usize, on: impl Fn(u32) -> bool + Sync) -> Self {
        let words = Paged::build(limit.div_ceil(64), |range, out: &mut Vec<u64>| {
            out.extend(range.map(|word| {
                let end = 64.min(limit - word * 64);
                (0..end).fold(0, |bits, bit| {
                    bits | u64::from(on((word * 64 + bit) as u32)) << bit
                })
            }));
        });
        Self { words, limit }
    }
    pub fn all(limit: usize) -> Self {
        let mut words = Paged::filled(limit.div_ceil(64), !0u64);
        if !limit.is_multiple_of(64) {
            words.set((limit / 64) as u32, (1 << (limit % 64)) - 1);
        }
        Self { words, limit }
    }
    pub fn limit(&self) -> usize {
        self.limit
    }
    #[inline]
    pub fn has(&self, i: u32) -> bool {
        self.words[i >> 6] >> (i & 63) & 1 == 1
    }
    /// Returns whether that changed anything.
    pub fn set(&mut self, i: u32, on: bool) -> bool {
        assert!((i as usize) < self.limit);
        let word = self.words[i >> 6];
        let new = if on {
            word | 1 << (i & 63)
        } else {
            word & !(1 << (i & 63))
        };
        if new != word {
            self.words.set(i >> 6, new);
        }
        new != word
    }
    /// Memory that this set does not share with `other`.
    pub fn bytes_beside(&self, other: &Self) -> usize {
        self.words.bytes_beside(Some(&other.words))
    }
    pub fn count(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|word| *word == 0)
    }
    /// The numbers in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        ones(self.words.chunks().flat_map(|(first, words)| {
            let words = words.iter().enumerate();
            words.map(move |(i, word)| ((first + i) as u32, *word))
        }))
    }
    pub fn to_vec(&self) -> Vec<u32> {
        let mut all = Vec::with_capacity(self.count());
        all.extend(self.iter());
        all
    }
    /// Numbers in only one of two sets, unless there are more than `most`.
    pub fn differing(&self, other: &Self, most: usize) -> Option<Vec<u32>> {
        if self.limit != other.limit {
            let limit = self.limit.max(other.limit);
            return self
                .with_limit(limit)
                .differing(&other.with_limit(limit), most);
        }
        let words = self.words.apart(&other.words).flatten();
        let words = words.map(|i| i as u32);
        let numbers = ones(words.map(|i| (i, self.words[i] ^ other.words[i])));
        let numbers: Vec<u32> = numbers.take(most.saturating_add(1)).collect();
        (numbers.len() <= most).then_some(numbers)
    }
    /// The same numbers with another limit above all of them.
    pub fn with_limit(&self, limit: usize) -> Self {
        let mut words = self.words.clone();
        let count = limit.div_ceil(64);
        if count < words.len() {
            words = Paged::from_slice(&words.iter().copied().take(count).collect::<Vec<_>>());
        }
        words.extend((words.len()..count).map(|_| 0));
        Self { words, limit }
    }
}

/// The numbers of the bits that are set in these words.
fn ones<I: Iterator<Item = (u32, u64)>>(words: I) -> impl Iterator<Item = u32> + use<I> {
    words.filter(|(_, bits)| *bits != 0).flat_map(|(i, bits)| {
        let mut rest = bits;
        std::iter::from_fn(move || {
            let bit = rest.trailing_zeros();
            (rest != 0).then(|| {
                rest &= rest - 1;
                i * 64 + bit
            })
        })
    })
}

/// Marks that are thrown away soon: memory is touched only where it is used, so a
/// small edit of a large mesh stays cheap.
pub(crate) struct Seen(Vec<u64>);

impl Seen {
    pub fn new(limit: usize) -> Self {
        Self(vec![0; limit.div_ceil(64)])
    }
    pub fn has(&self, i: u32) -> bool {
        self.0[(i >> 6) as usize] >> (i & 63) & 1 == 1
    }
    /// Returns whether it was new.
    pub fn insert(&mut self, i: u32) -> bool {
        let word = &mut self.0[(i >> 6) as usize];
        let bit = 1 << (i & 63);
        let new = *word & bit == 0;
        *word |= bit;
        new
    }
    pub fn into_marks(self, limit: usize) -> Marks {
        Marks {
            words: Paged::sparse(&self.0),
            limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_share_pages_until_they_change() {
        let first = Paged::build(3 * PAGE + 7, |range, out| {
            out.extend(range.map(|i| i as u32));
        });
        let mut second = first.clone();
        assert_eq!(second.apart(&first).count(), 0);
        second.set(PAGE as u32 + 3, 5);
        assert_eq!(first[PAGE as u32 + 3], PAGE as u32 + 3);
        assert_eq!(second[PAGE as u32 + 3], 5);
        let apart: Vec<_> = second.apart(&first).collect();
        assert_eq!(apart, vec![PAGE..2 * PAGE]);
        assert_eq!(second.bytes_beside(Some(&first)), 4 * PAGE);
        second.extend([1, 2]);
        assert_eq!(second.len(), first.len() + 2);
        assert_eq!(second.apart(&first).count(), 2);
        assert!(second != first);
        second.set(PAGE as u32 + 3, PAGE as u32 + 3);
        let same = second.iter().zip(first.iter()).all(|(a, b)| a == b);
        assert!(same);
    }

    #[test]
    fn runs_stay_side_by_side_whatever_their_length() {
        let run = |start: usize, len: usize| -> Vec<u32> {
            (start..start + len).map(|i| i as u32).collect()
        };
        let sizes = [3, PAGE - 5, 4, 3 * PAGE + 9, 2, PAGE, 1, PAGE + 1, 7];
        let mut writer = Writer::new();
        let mut added = Paged::default();
        let mut starts = Vec::new();
        for (i, size) in sizes.iter().enumerate() {
            let values = run(i * 100_000, *size);
            starts.push([writer.run(&values) as u32, added.push_run(&values)]);
        }
        let written = writer.finish();
        for (i, size) in sizes.iter().enumerate() {
            let values = run(i * 100_000, *size);
            assert_eq!(written.run(starts[i][0], *size as u32), values);
            assert_eq!(added.run(starts[i][1], *size as u32), values);
        }
        // Writing into a long run reaches all of its pages, but no copy.
        let before = added.clone();
        let long = starts[3][1] + PAGE as u32 + 1;
        added.set(long, 1);
        assert_eq!(added[long], 1);
        assert_eq!(added.run(starts[3][1], sizes[3] as u32)[PAGE + 1], 1);
        assert_eq!(before[long], 300_000 + PAGE as u32 + 1);
        added.set_run(starts[4][1], &[8, 9]);
        assert_eq!(added.run(starts[4][1], 2), [8, 9]);
    }

    #[test]
    fn marks_count_and_compare() {
        let mut marks = Marks::new(300_000);
        assert!(marks.is_empty());
        for i in [0, 63, 64, 270_000, 299_999] {
            assert!(marks.set(i, true));
            assert!(!marks.set(i, true));
        }
        assert_eq!(marks.to_vec(), [0, 63, 64, 270_000, 299_999]);
        let mut other = marks.clone();
        other.set(64, false);
        other.set(65, true);
        assert_eq!(marks.differing(&other, 2).unwrap(), [64, 65]);
        assert!(marks.differing(&other, 1).is_none());
        assert_eq!(Marks::all(70).count(), 70);
        assert_eq!(Marks::of(130, |i| i % 2 == 0).count(), 65);
        assert_eq!(marks.with_limit(400_000).count(), 5);
    }
}
