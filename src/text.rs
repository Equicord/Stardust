use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone)]
pub struct Str(Rc<Text>);

#[derive(Clone)]
struct Text {
    text: String,
    units: Cell<Option<u32>>,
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

    pub(crate) fn capacity(&self) -> usize {
        self.0.text.capacity()
    }

    pub(crate) fn is_unique(&self) -> bool {
        Rc::strong_count(&self.0) == 1
    }

    pub(crate) fn make_mut(&mut self) -> &mut String {
        let text = Rc::make_mut(&mut self.0);
        text.units.set(None);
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
