use std::collections::BTreeSet;

pub(crate) trait Placed { fn coordinate(&self) -> [u32; 2]; fn place(&mut self, at: [u32; 2]); }

pub(crate) struct PageList<P> { pages: Vec<P>, places: BTreeSet<([u32; 2], usize)> }
impl<P> Default for PageList<P> { fn default() -> Self { Self { pages: Vec::new(), places: BTreeSet::new() } } }
impl<P> std::ops::Deref for PageList<P> { type Target = [P]; fn deref(&self) -> &[P] { &self.pages } }
impl<P> std::ops::IndexMut<usize> for PageList<P> { fn index_mut(&mut self, index: usize) -> &mut P { &mut self.pages[index] } }
impl<P> std::ops::Index<usize> for PageList<P> { type Output = P; fn index(&self, index: usize) -> &P { &self.pages[index] } }
impl<'a, P> IntoIterator for &'a PageList<P> { type Item = &'a P; type IntoIter = std::slice::Iter<'a, P>; fn into_iter(self) -> Self::IntoIter { self.pages.iter() } }
impl<'a, P> IntoIterator for &'a mut PageList<P> { type Item = &'a mut P; type IntoIter = std::slice::IterMut<'a, P>; fn into_iter(self) -> Self::IntoIter { self.pages.iter_mut() } }
impl<P: Placed> Extend<P> for PageList<P> { fn extend<I: IntoIterator<Item = P>>(&mut self, pages: I) { for page in pages { self.push(page); } } }
impl<P: Placed> FromIterator<P> for PageList<P> { fn from_iter<I: IntoIterator<Item = P>>(pages: I) -> Self { let mut list = Self::default(); list.extend(pages); list } }
impl<P: Placed> PageList<P> {
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, P> { self.pages.iter_mut() }
    fn indices(&self, at: [u32; 2]) -> impl Iterator<Item = usize> + '_ { self.places.range((at, 0)..=(at, usize::MAX)).map(|&(_, index)| index) }
    pub fn index_of(&self, at: [u32; 2]) -> Option<usize> { self.indices(at).next() }
    pub fn at(&self, at: [u32; 2]) -> Option<&P> { self.index_of(at).map(|index| &self.pages[index]) }
    pub fn at_mut(&mut self, at: [u32; 2]) -> Option<&mut P> { self.index_of(at).map(|index| &mut self.pages[index]) }
    pub fn all_at(&self, at: [u32; 2]) -> impl Iterator<Item = &P> + '_ { self.indices(at).map(|index| &self.pages[index]) }
    pub fn index_where(&self, at: [u32; 2], fits: impl Fn(&P) -> bool) -> Option<usize> { self.indices(at).find(|&index| fits(&self.pages[index])) }
    pub fn push(&mut self, page: P) { self.places.insert((page.coordinate(), self.pages.len())); self.pages.push(page); }
    pub fn put(&mut self, page: P) { match self.at_mut(page.coordinate()) { Some(held) => *held = page, None => self.push(page) } }
    pub fn clear(&mut self) { self.pages.clear(); self.places.clear(); }
    pub fn retain(&mut self, keep: impl FnMut(&P) -> bool) {
        let before = self.pages.len();
        self.pages.retain(keep);
        if self.pages.len() != before { self.reindex(); }
    }
    pub fn take_where(&mut self, mut take: impl FnMut(&P) -> bool) -> Vec<P> {
        let taken: Vec<_> = self.pages.extract_if(.., |page| take(page)).collect();
        if !taken.is_empty() { self.reindex(); }
        taken
    }
    pub fn take_first(&mut self, count: usize) -> Vec<P> {
        let taken = self.pages.drain(..count).collect();
        if count > 0 { self.reindex(); }
        taken
    }
    pub fn move_to(&mut self, index: usize, at: [u32; 2]) -> &mut P {
        let page = &mut self.pages[index];
        self.places.remove(&(page.coordinate(), index));
        self.places.insert((at, index));
        page.place(at);
        page
    }
    pub fn swap_remove(&mut self, index: usize) -> P {
        let page = self.pages.swap_remove(index);
        self.places.remove(&(page.coordinate(), index));
        if let Some(moved) = self.pages.get(index) { self.places.remove(&(moved.coordinate(), self.pages.len())); self.places.insert((moved.coordinate(), index)); }
        page
    }
    fn reindex(&mut self) { self.places = self.pages.iter().enumerate().map(|(index, page)| (page.coordinate(), index)).collect(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Page([u32; 2], u32);
    impl Placed for Page { fn coordinate(&self) -> [u32; 2] { self.0 } fn place(&mut self, at: [u32; 2]) { self.0 = at; } }

    #[test]
    fn lookups_match_a_search_through_every_page_after_each_change() {
        let agrees = |list: &PageList<Page>, plain: &[Page]| {
            assert_eq!(&**list, plain);
            for at in (0..36).map(|i| [i % 6, i / 6]) {
                let found: Vec<_> = plain.iter().filter(|page| page.0 == at).collect();
                assert_eq!(list.all_at(at).collect::<Vec<_>>(), found, "{at:?}");
                assert_eq!(list.at(at), found.first().copied());
                assert_eq!(list.index_where(at, |page| page.1 % 2 == 1), plain.iter().position(|page| page.0 == at && page.1 % 2 == 1));
            }
        };
        let mut plain: Vec<_> = (0..40).map(|i| Page([i * 5 % 6, i * 7 % 6], i)).collect();
        let mut list: PageList<_> = plain.iter().cloned().collect(); agrees(&list, &plain);
        list.put(Page([0, 0], 90)); plain[0].1 = 90; agrees(&list, &plain);
        list.put(Page([5, 4], 91)); plain.push(Page([5, 4], 91)); agrees(&list, &plain);
        assert_eq!(*list.move_to(8, [1, 1]), Page([1, 1], 8)); plain[8].0 = [1, 1]; agrees(&list, &plain);
        for index in [3, plain.len() - 2] { assert_eq!(list.swap_remove(index), plain.swap_remove(index)); agrees(&list, &plain); }
        assert_eq!(list.take_where(|page| page.1 % 3 == 0), plain.extract_if(.., |page| page.1 % 3 == 0).collect::<Vec<_>>()); agrees(&list, &plain);
        list.retain(|page| page.1 > 4); plain.retain(|page| page.1 > 4); agrees(&list, &plain);
        assert_eq!(list.take_first(1), [plain.remove(0)]); agrees(&list, &plain);
        list.at_mut(plain[0].0).unwrap().1 = 77; plain[0].1 = 77; agrees(&list, &plain);
        list.clear(); agrees(&list, &[]);
    }
}
