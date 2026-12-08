//! ターミナルの並び（019：複数ターミナル）。
//!
//! 開いた順の並びと前面の 1 つを持つ。ID は 1 から振り、ウィンドウの中で使い回さない。
//! 表示の番号は、使っていない最小の正の整数で、閉じるまで変わらない。OS・GUI に依存しない。

/// ターミナルの ID。1 から。ウィンドウの中で使い回さない。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TermId(pub u32);

/// 並びの 1 件。
pub struct Entry<T> {
    pub id: TermId,
    /// 表示の番号。使っていない最小の正の整数。閉じるまで不変。
    pub number: u32,
    /// 加える直前に前面だったもの（起動の失敗で戻る先）。
    opened_from: Option<TermId>,
    pub value: T,
}

/// 開いた順の並びと前面。空でなければ `active < items.len()`。
pub struct TermList<T> {
    items: Vec<Entry<T>>,
    active: usize,
    next_id: u32,
}

impl<T> Default for TermList<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> TermList<T> {
    pub const fn new() -> Self {
        Self {
            items: Vec::new(),
            active: 0,
            next_id: 1,
        }
    }

    /// 末尾に加えて前面にする。
    pub fn push(&mut self, value: T) -> TermId {
        let id = TermId(self.next_id);
        self.next_id += 1;
        let mut number = 1;
        while self.items.iter().any(|e| e.number == number) {
            number += 1;
        }
        let opened_from = self.active_id();
        self.items.push(Entry {
            id,
            number,
            opened_from,
            value,
        });
        self.active = self.items.len() - 1;
        id
    }

    fn index_of(&self, id: TermId) -> Option<usize> {
        self.items.iter().position(|e| e.id == id)
    }

    /// 前面が変わったら true。無い ID・既に前面なら false。
    pub fn activate(&mut self, id: TermId) -> bool {
        match self.index_of(id) {
            Some(i) if i != self.active => {
                self.active = i;
                true
            }
            _ => false,
        }
    }

    /// 右隣を前面にする。右端では左端へ。1 つ以下なら false。
    pub fn activate_next(&mut self) -> bool {
        let n = self.items.len();
        if n < 2 {
            return false;
        }
        self.active = (self.active + 1) % n;
        true
    }

    /// 左隣を前面にする。左端では右端へ。1 つ以下なら false。
    pub fn activate_prev(&mut self) -> bool {
        let n = self.items.len();
        if n < 2 {
            return false;
        }
        self.active = (self.active + n - 1) % n;
        true
    }

    /// 除く。前面なら右隣（無ければ左隣）を前面に。後ろなら前面は不変。
    pub fn remove(&mut self, id: TermId) -> Option<T> {
        let i = self.index_of(id)?;
        let active_id = self.active_id();
        let e = self.items.remove(i);
        if self.items.is_empty() {
            self.active = 0;
        } else if active_id == Some(id) {
            self.active = i.min(self.items.len() - 1);
        } else if i < self.active {
            self.active -= 1;
        }
        Some(e.value)
    }

    /// 起動の失敗で除く。前面なら、あれば `opened_from` を前面に。無ければ `remove` と同じ。
    pub fn remove_failed(&mut self, id: TermId) -> Option<T> {
        let i = self.index_of(id)?;
        let back = if self.active_id() == Some(id) {
            self.items[i].opened_from
        } else {
            None
        };
        let v = self.remove(id)?;
        if let Some(b) = back.and_then(|b| self.index_of(b)) {
            self.active = b;
        }
        Some(v)
    }

    pub fn active(&self) -> Option<&Entry<T>> {
        self.items.get(self.active)
    }

    pub fn active_mut(&mut self) -> Option<&mut Entry<T>> {
        self.items.get_mut(self.active)
    }

    pub fn active_id(&self) -> Option<TermId> {
        self.active().map(|e| e.id)
    }

    pub fn get(&self, id: TermId) -> Option<&Entry<T>> {
        self.items.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: TermId) -> Option<&mut Entry<T>> {
        self.items.iter_mut().find(|e| e.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry<T>> {
        self.items.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Entry<T>> {
        self.items.iter_mut()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(l: &TermList<()>) -> Vec<u32> {
        l.iter().map(|e| e.number).collect()
    }

    fn list(n: usize) -> (TermList<()>, Vec<TermId>) {
        let mut l = TermList::new();
        let ids = (0..n).map(|_| l.push(())).collect();
        (l, ids)
    }

    #[test]
    fn tl01_empty() {
        let mut l = TermList::<()>::new();
        assert!(l.active().is_none() && l.is_empty());
        assert!(!l.activate_next() && !l.activate_prev());
    }

    #[test]
    fn tl02_push_three() {
        let (l, ids) = list(3);
        assert_eq!(numbers(&l), [1, 2, 3]);
        assert_eq!(l.active_id(), Some(ids[2]));
    }

    #[test]
    fn tl03_smallest_unused_number() {
        let (mut l, ids) = list(3);
        l.remove(ids[1]);
        let id = l.push(());
        assert_eq!(l.active().unwrap().number, 2);
        assert_eq!(numbers(&l), [1, 3, 2]);
        assert_eq!(id, TermId(4));
    }

    #[test]
    fn tl04_remove_active() {
        // 先頭・中間・末尾 → 右隣・右隣・左隣
        for (at, expect) in [(0, 1), (1, 2), (2, 1)] {
            let (mut l, ids) = list(3);
            l.activate(ids[at]);
            l.remove(ids[at]);
            assert_eq!(l.active_id(), Some(ids[expect]), "{at}");
        }
    }

    #[test]
    fn tl05_remove_background_keeps_active() {
        let (mut l, ids) = list(4);
        l.activate(ids[2]);
        l.remove(ids[0]);
        assert_eq!(l.active_id(), Some(ids[2]));
        l.remove(ids[3]);
        assert_eq!(l.active_id(), Some(ids[2]));
    }

    #[test]
    fn tl06_remove_last_then_push() {
        let (mut l, ids) = list(1);
        assert!(l.remove(ids[0]).is_some());
        assert!(l.is_empty() && l.active().is_none());
        let id = l.push(());
        assert_eq!(l.active().unwrap().number, 1);
        assert_ne!(id, ids[0]);
    }

    #[test]
    fn tl07_wrap() {
        let (mut l, ids) = list(3);
        assert!(l.activate_next());
        assert_eq!(l.active_id(), Some(ids[0]));
        assert!(l.activate_prev());
        assert_eq!(l.active_id(), Some(ids[2]));
        let (mut one, _) = list(1);
        assert!(!one.activate_next() && !one.activate_prev());
    }

    #[test]
    fn tl08_failed_returns_to_opened_from() {
        let (mut l, ids) = list(3);
        l.activate(ids[0]);
        let four = l.push(());
        assert!(l.remove_failed(four).is_some());
        assert_eq!(l.active_id(), Some(ids[0]));
    }

    #[test]
    fn tl09_failed_fallbacks() {
        // 戻る先が閉じている → remove と同じ（左隣）
        let (mut l, ids) = list(2);
        l.activate(ids[0]);
        let three = l.push(());
        l.remove(ids[0]);
        l.remove_failed(three);
        assert_eq!(l.active_id(), Some(ids[1]));
        // 失敗の前に別のタブへ移った → 前面は不変
        let (mut l, ids) = list(2);
        l.activate(ids[0]);
        let three = l.push(());
        l.activate(ids[1]);
        l.remove_failed(three);
        assert_eq!(l.active_id(), Some(ids[1]));
    }

    #[test]
    fn tl10_unknown_id() {
        let (mut l, ids) = list(2);
        assert!(!l.activate(TermId(99)));
        assert!(l.remove(TermId(99)).is_none() && l.remove_failed(TermId(99)).is_none());
        assert_eq!(l.len(), 2);
        assert_eq!(l.active_id(), Some(ids[1]));
        assert!(!l.activate(ids[1]));
    }
}
