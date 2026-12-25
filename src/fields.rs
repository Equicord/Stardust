use super::{Str, Value, array_index};

const SCANNED: usize = 8;

#[derive(Clone)]
pub(super) struct Field {
    pub key: Str,
    pub value: Value,
    pub mutable: bool,
    pub enumerable: bool,
    pub configurable: bool,
    pub symbol: bool,
}

#[derive(Clone, Default)]
pub(super) struct Fields {
    entries: Vec<Field>,
    table: Vec<u32>,
}

pub(super) trait Name {
    fn text(&self) -> &str;
    fn hash(&self) -> u32;
    fn same(&self, field: &Field) -> bool;
    fn names(&self, field: &Field) -> bool;
    fn owned(&self) -> Str;
    fn is_symbol(&self) -> bool {
        false
    }
}

impl Name for str {
    fn text(&self) -> &str {
        self
    }

    fn hash(&self) -> u32 {
        Str::hash_text(self)
    }

    fn same(&self, _: &Field) -> bool {
        false
    }

    fn names(&self, field: &Field) -> bool {
        !field.symbol && field.key == *self
    }

    fn owned(&self) -> Str {
        self.into()
    }
}

impl Name for Str {
    fn text(&self) -> &str {
        self
    }

    fn hash(&self) -> u32 {
        self.cached_hash()
    }

    fn same(&self, field: &Field) -> bool {
        !field.symbol && Str::same(self, &field.key)
    }

    fn names(&self, field: &Field) -> bool {
        !field.symbol && *self == field.key
    }

    fn owned(&self) -> Str {
        self.clone()
    }
}

impl Fields {
    pub fn with_capacity(count: usize) -> Self {
        Self {
            entries: Vec::with_capacity(count),
            table: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Field> {
        self.entries.iter()
    }

    pub fn listed(&self) -> impl Iterator<Item = &Field> {
        let listed = self
            .entries
            .iter()
            .filter(|field| field.enumerable && !field.symbol);
        let mut indexed: Vec<_> = listed
            .clone()
            .filter_map(|field| Some((array_index(&field.key)?, field)))
            .collect();
        indexed.sort_unstable_by_key(|(index, _)| *index);
        indexed
            .into_iter()
            .map(|(_, field)| field)
            .chain(listed.filter(|field| array_index(&field.key).is_none()))
    }

    #[inline(always)]
    pub fn find<N: Name + ?Sized>(&self, name: &N) -> Option<usize> {
        if self.table.is_empty() {
            return self
                .entries
                .iter()
                .position(|field| name.same(field))
                .or_else(|| self.entries.iter().position(|field| name.names(field)));
        }
        let mask = self.table.len() - 1;
        let mut slot = name.hash() as usize & mask;
        loop {
            let index = self.table[slot].checked_sub(1)? as usize;
            if name.names(&self.entries[index]) {
                return Some(index);
            }
            slot = (slot + 1) & mask;
        }
    }

    pub fn get<N: Name + ?Sized>(&self, name: &N) -> Option<&Value> {
        self.find(name).map(|index| &self.entries[index].value)
    }

    pub fn contains<N: Name + ?Sized>(&self, name: &N) -> bool {
        self.find(name).is_some()
    }

    pub fn at(&self, index: usize) -> Option<&Field> {
        self.entries.get(index)
    }

    pub fn at_mut(&mut self, index: usize) -> Option<&mut Field> {
        self.entries.get_mut(index)
    }

    pub fn insert(&mut self, key: Str, value: Value, mutable: bool) {
        if let Some(index) = self.find(&key) {
            let field = &mut self.entries[index];
            field.value = value;
            field.mutable = mutable;
        } else {
            self.push(key, value, mutable);
        }
    }

    pub fn insert_key<N: Name + ?Sized>(&mut self, key: &N, value: Value, mutable: bool) {
        if let Some(index) = self.find(key) {
            let field = &mut self.entries[index];
            field.value = value;
            field.mutable = mutable;
        } else if key.is_symbol() {
            self.push_symbol(key.owned(), value, mutable);
        } else {
            self.push(key.owned(), value, mutable);
        }
    }

    pub fn configure<N: Name + ?Sized>(&mut self, name: &N, enumerable: bool, configurable: bool) {
        if let Some(index) = self.find(name) {
            self.entries[index].enumerable = enumerable;
            self.entries[index].configurable = configurable;
        }
    }

    pub fn hide(&mut self) {
        for field in &mut self.entries {
            field.enumerable = false;
        }
    }

    pub fn hide_all(&mut self) {
        for field in &mut self.entries {
            field.enumerable = false;
            field.configurable = true;
        }
    }

    pub fn push(&mut self, key: Str, value: Value, mutable: bool) {
        self.push_entry(key, value, mutable, false);
    }

    pub fn push_symbol(&mut self, key: Str, value: Value, mutable: bool) {
        self.push_entry(key, value, mutable, true);
    }

    fn push_entry(&mut self, key: Str, value: Value, mutable: bool, symbol: bool) {
        self.entries.push(Field {
            key,
            value,
            mutable,
            enumerable: true,
            configurable: mutable,
            symbol,
        });
        if self.entries.len() > SCANNED {
            if self.entries.len() * 2 > self.table.len() {
                self.index();
            } else {
                self.place(self.entries.len() - 1);
            }
        }
    }

    pub fn remove(&mut self, index: usize) {
        self.entries.remove(index);
        self.index();
    }

    pub fn retain(&mut self, keep: impl FnMut(&Field) -> bool) {
        self.entries.retain(keep);
        self.index();
    }

    fn index(&mut self) {
        self.table.clear();
        if self.entries.len() > SCANNED {
            self.table
                .resize((self.entries.len() * 4).next_power_of_two(), 0);
            for index in 0..self.entries.len() {
                self.place(index);
            }
        }
    }

    fn place(&mut self, index: usize) {
        let mask = self.table.len() - 1;
        let mut slot = self.entries[index].key.cached_hash() as usize & mask;
        while self.table[slot] != 0 {
            slot = (slot + 1) & mask;
        }
        self.table[slot] = index as u32 + 1;
    }
}

impl<'a> IntoIterator for &'a Fields {
    type Item = &'a Field;
    type IntoIter = std::slice::Iter<'a, Field>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
