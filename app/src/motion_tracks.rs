//! A project snapshot owns its channel names and shares immutable key arrays.
//! Editing a channel detaches that row alone. The on-disk representation is
//! still a map from names to arrays, with no IDs or reference metadata.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, btree_map},
    ops::Index,
    sync::Arc,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrackMap<T>(pub(super) BTreeMap<String, Arc<Vec<T>>>);

impl<T> TrackMap<T> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &String> + ExactSizeIterator {
        self.0.keys()
    }
    pub fn contains_key(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
    pub fn get(&self, name: &str) -> Option<&Vec<T>> {
        self.0.get(name).map(Arc::as_ref)
    }
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &Vec<T>> + ExactSizeIterator + Clone {
        self.0.values().map(Arc::as_ref)
    }
    pub fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }
    pub fn insert(&mut self, name: String, keys: Vec<T>) -> Option<Arc<Vec<T>>> {
        self.0.insert(name, Arc::new(keys))
    }
    pub fn restore(&mut self, name: String, keys: Arc<Vec<T>>) {
        self.0.insert(name, keys);
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&String, &Vec<T>) -> bool) {
        self.0.retain(|name, keys| keep(name, keys));
    }
    pub fn remove(&mut self, name: &str) -> Option<Arc<Vec<T>>> {
        self.0.remove(name)
    }
}

impl<T: Clone> TrackMap<T> {
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Vec<T>> {
        self.0.get_mut(name).map(Arc::make_mut)
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Vec<T>> {
        self.0.values_mut().map(Arc::make_mut)
    }
    pub fn entry(&mut self, name: String) -> TrackEntry<'_, T> {
        TrackEntry(self.0.entry(name))
    }
}
pub struct TrackEntry<'a, T>(btree_map::Entry<'a, String, Arc<Vec<T>>>);
impl<'a, T: Clone> TrackEntry<'a, T> {
    pub fn or_default(self) -> &'a mut Vec<T> {
        Arc::make_mut(self.0.or_default())
    }
}

impl<T> Index<&str> for TrackMap<T> {
    type Output = Vec<T>;
    fn index(&self, name: &str) -> &Self::Output {
        self.0[name].as_ref()
    }
}

impl<'a, T> IntoIterator for &'a TrackMap<T> {
    type Item = (&'a String, &'a Vec<T>);
    type IntoIter = std::iter::Map<
        btree_map::Iter<'a, String, Arc<Vec<T>>>,
        fn((&'a String, &'a Arc<Vec<T>>)) -> Self::Item,
    >;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(name, keys)| (name, keys.as_ref()))
    }
}

impl<T: Clone> IntoIterator for TrackMap<T> {
    type Item = (String, Vec<T>);
    type IntoIter = std::iter::Map<
        btree_map::IntoIter<String, Arc<Vec<T>>>,
        fn((String, Arc<Vec<T>>)) -> Self::Item,
    >;
    fn into_iter(self) -> Self::IntoIter {
        self.0
            .into_iter()
            .map(|(name, keys)| (name, Arc::unwrap_or_clone(keys)))
    }
}

impl<T> FromIterator<(String, Vec<T>)> for TrackMap<T> {
    fn from_iter<I: IntoIterator<Item = (String, Vec<T>)>>(iter: I) -> Self {
        Self(iter.into_iter().map(|(k, v)| (k, Arc::new(v))).collect())
    }
}
