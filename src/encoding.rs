use super::{Error, Heap, Value};
use base64::Engine;
use base64::alphabet::STANDARD as ALPHABET;
use base64::engine::general_purpose::{GeneralPurpose, NO_PAD, STANDARD};
use std::ops::Range;

const FORGIVING: GeneralPurpose =
    GeneralPurpose::new(&ALPHABET, NO_PAD.with_decode_allow_trailing_bits(true));

pub(super) fn btoa(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let text = args.first().unwrap_or(&Value::Undefined).text()?;
    if fuel.nth(text.len() / 16).is_none() {
        return Err(Error::InstructionLimit);
    }
    if base64::encoded_len(text.len(), true).is_none_or(|size| size > heap.remaining) {
        return Err(Error::HeapLimit);
    }
    let bytes = text
        .chars()
        .map(|c| u8::try_from(c).ok())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| Error::Script("btoa takes Latin-1 text only".into()))?;
    Ok(Value::String(STANDARD.encode(bytes).into()))
}

pub(super) fn atob(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let text = args.first().unwrap_or(&Value::Undefined).text()?;
    if fuel.nth(text.len() / 16).is_none() {
        return Err(Error::InstructionLimit);
    }
    if text.len().saturating_mul(2) > heap.remaining {
        return Err(Error::HeapLimit);
    }
    let mut encoded = text.as_bytes().to_vec();
    encoded.retain(|byte| !byte.is_ascii_whitespace());
    if encoded.len() % 4 == 0 {
        for _ in 0..2 {
            encoded.pop_if(|byte| *byte == b'=');
        }
    }
    let bytes = FORGIVING
        .decode(encoded)
        .map_err(|_| Error::Script("atob got invalid base64".into()))?;
    let text: String = bytes.into_iter().map(char::from).collect();
    Ok(Value::String(text.into()))
}
