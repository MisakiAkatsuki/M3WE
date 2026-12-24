use super::Selection;
use std::borrow::BorrowMut;
use std::collections::BTreeMap;

pub enum Marquee<T> {
    Replace(T),
    Add(T),
    Remove(T),
}

impl<T: Default> Marquee<T> {
    pub(crate) fn begin(selected: &mut T, shift: bool, ctrl: bool) -> Self {
        match (shift, ctrl) {
            (true, true) => Self::Remove(T::default()),
            (false, false) => Self::Replace(std::mem::take(selected)),
            _ => Self::Add(T::default()),
        }
    }
}

impl<T> Marquee<T> {
    pub(crate) fn removing(&self) -> bool {
        matches!(self, Self::Remove(_))
    }

    pub(crate) fn affected<'a>(&'a self, selected: &'a T) -> &'a T {
        match self {
            Self::Replace(_) => selected,
            Self::Add(added) => added,
            Self::Remove(removed) => removed,
        }
    }

    pub(crate) fn hint(&self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Replace(_), false) => "範囲選択　Esc で元の選択に戻す",
            (Self::Add(_), false) => "選択に追加　Esc で元の選択に戻す",
            (Self::Remove(_), false) => "選択から外す　Esc で元の選択に戻す",
            (Self::Replace(_), true) => "Select keys    Esc to restore the previous selection",
            (Self::Add(_), true) => "Add to selection    Esc to restore the previous selection",
            (Self::Remove(_), true) => "Deselect keys    Esc to restore the previous selection",
        }
    }

}

// The active row also backs the property inspector. Mirror each change
// instead of copying that entire row every time the pointer moves.
fn update_delta(
    selected: &mut Selection, mut active: Option<&mut Selection>,
    changed: &Selection, inside: &mut Selection, remove: bool,
) {
    let mut set = |frame: u32, on: bool| {
        let updated = if on { selected.insert(frame) } else { selected.remove(&frame) };
        if updated && let Some(row) = active.as_deref_mut() {
            if on { row.insert(frame); } else { row.remove(&frame); }
        }
        updated
    };
    for &f in changed.difference(inside) {
        set(f, remove);
    }
    // A frame selected before an additive drag must survive both a
    // shrinking rectangle and Escape. The inverse holds for removal.
    inside.retain(|f| changed.contains(f) || set(*f, !remove));
}

impl Marquee<Selection> {
    pub(crate) fn update(&mut self, selected: &mut Selection, mut inside: Selection) {
        let remove = self.removing();
        match self {
            Self::Replace(_) => *selected = inside,
            Self::Add(changed) | Self::Remove(changed) => {
                update_delta(selected, None, changed, &mut inside, remove);
                *changed = inside;
            }
        }
    }

    pub(crate) fn cancel(mut self, selected: &mut Selection) {
        if let Self::Replace(previous) = self {
            *selected = previous;
        } else {
            self.update(selected, Selection::new());
        }
    }
}

impl<T> Marquee<T> {
    pub(super) fn update_rows<K: Ord + Clone>(
        &mut self, selected: &mut T, mut inside: BTreeMap<K, Selection>,
        mut active: Option<(&K, &mut Selection)>,
    ) where T: From<BTreeMap<K, Selection>> + BorrowMut<BTreeMap<K, Selection>> {
        let remove = self.removing();
        let changed = match self {
            Self::Replace(_) => {
                if let Some((key, row)) = active {
                    *row = inside.get(key).cloned().unwrap_or_default();
                }
                *selected = inside.into();
                return;
            }
            Self::Add(changed) | Self::Remove(changed) => changed,
        };
        // A row which just left the rectangle needs one final empty update.
        // Offscreen selections outside the gesture are never visited.
        let delta: &BTreeMap<K, Selection> = std::borrow::Borrow::borrow(&*changed);
        if delta.is_empty() && inside.is_empty() { return; }
        let rows = selected.borrow_mut();
        for key in delta.keys() {
            inside.entry(key.clone()).or_default();
        }
        let empty = Selection::new();
        inside.retain(|key, hits| {
            let mirror = active.as_mut().and_then(|(target, row)| {
                if *target == key { Some(&mut **row) } else { None }
            });
            let row = rows.entry(key.clone()).or_default();
            update_delta(row, mirror, delta.get(key).unwrap_or(&empty), hits, remove);
            if row.is_empty() { rows.remove(key); }
            !hits.is_empty()
        });
        *changed = inside.into();
    }

    pub(super) fn cancel_rows<K: Ord + Clone>(mut self, selected: &mut T, active: Option<(&K, &mut Selection)>)
    where T: From<BTreeMap<K, Selection>> + BorrowMut<BTreeMap<K, Selection>> {
        if let Self::Replace(previous) = self {
            if let Some((key, row)) = active {
                *row = previous.borrow().get(key).cloned().unwrap_or_default();
            }
            *selected = previous;
        } else {
            self.update_rows(selected, BTreeMap::new(), active);
        }
    }
}
