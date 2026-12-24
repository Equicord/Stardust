use std::cell::{Cell, RefCell};
use std::hash::BuildHasher;
use std::rc::Rc;

#[derive(Clone)]
pub struct Str(Rc<Text>);

#[derive(Clone)]
struct Text {
    text: String,
    units: Cell<Option<u32>>,
    hash: Cell<u32>,
}

impl Str {
    pub(crate) const OVERHEAD: usize = size_of::<Text>() + 2 * size_of::<usize>();

    pub fn as_str(&self) -> &str {
        &self.0.text
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn units(&self) -> usize {
        if let Some(units) = self.0.units.get() {
            return units as usize;
        }
        let units = self.0.text.encode_utf16().count();
        self.0.units.set(u32::try_from(units).ok());
        units
    }

    pub(crate) fn is_ascii(&self) -> bool {
        self.units() == self.0.text.len()
    }

    pub(crate) fn byte(&self, index: usize) -> Option<u8> {
        (self.0.units.get()? as usize == self.0.text.len())
            .then(|| self.0.text.as_bytes().get(index).copied())?
    }

    pub(crate) fn common(text: &'static str) -> Self {
        thread_local! {
            static COMMON: RefCell<Vec<(&'static str, Str)>> = const { RefCell::new(Vec::new()) };
        }
        COMMON.with_borrow_mut(|common| {
            if let Some((_, found)) = common.iter().find(|(name, _)| *name == text) {
                return found.clone();
            }
            common.push((text, text.into()));
            text.into()
        })
    }

    pub(crate) fn ascii(byte: u8) -> Self {
        thread_local! {
            static CHARS: [Str; 128] =
                std::array::from_fn(|i| char::from(i as u8).to_string().into());
        }
        CHARS.with(|chars| chars[usize::from(byte & 127)].clone())
    }

    pub(crate) fn hash_text(text: &str) -> u32 {
        thread_local! {
            static KEYS: std::hash::RandomState = std::hash::RandomState::new();
        }
        (KEYS.with(|keys| keys.hash_one(text)) as u32).max(1)
    }

    pub(crate) fn cached_hash(&self) -> u32 {
        if self.0.hash.get() == 0 {
            self.0.hash.set(Self::hash_text(&self.0.text));
        }
        self.0.hash.get()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.0.text.capacity()
    }

    pub(crate) fn is_unique(&self) -> bool {
        Rc::strong_count(&self.0) == 1
    }

    pub(crate) fn make_mut(&mut self) -> &mut String {
        let text = Rc::make_mut(&mut self.0);
        text.units.set(None);
        text.hash.set(0);
        &mut text.text
    }
}

impl std::ops::Deref for Str {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0.text
    }
}

impl AsRef<str> for Str {
    fn as_ref(&self) -> &str {
        &self.0.text
    }
}

impl From<String> for Str {
    fn from(text: String) -> Self {
        Self(Rc::new(Text {
            text,
            units: Cell::new(None),
            hash: Cell::new(0),
        }))
    }
}

impl From<&str> for Str {
    fn from(text: &str) -> Self {
        String::from(text).into()
    }
}

impl From<std::borrow::Cow<'_, str>> for Str {
    fn from(text: std::borrow::Cow<'_, str>) -> Self {
        text.into_owned().into()
    }
}

impl From<Str> for String {
    fn from(text: Str) -> Self {
        Rc::try_unwrap(text.0).map_or_else(|shared| shared.text.clone(), |owned| owned.text)
    }
}

impl PartialEq for Str {
    fn eq(&self, other: &Self) -> bool {
        self.same(other) || self.0.text == other.0.text
    }
}

impl PartialEq<str> for Str {
    fn eq(&self, other: &str) -> bool {
        self.0.text == other
    }
}

impl PartialEq<&str> for Str {
    fn eq(&self, other: &&str) -> bool {
        self.0.text == *other
    }
}

impl std::fmt::Debug for Str {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.text.fmt(f)
    }
}

impl std::fmt::Display for Str {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.text)
    }
}

impl Eq for Str {}

impl std::hash::Hash for Str {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl std::borrow::Borrow<str> for Str {
    fn borrow(&self) -> &str {
        self
    }
}
