use crate::{Error, Str};
use oxc_syntax::{
    number::ToJsString,
    operator::{BinaryOperator, UnaryOperator},
};
use std::cmp::Ordering;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(Box<i128>),
    String(Str),
    Bytes(Rc<Vec<u8>>),
    Ref(usize),
}

impl Value {
    pub(crate) fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(value) => *value,
            Self::BigInt(n) => **n != 0,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::String(value) => !value.is_empty(),
            Self::Bytes(_) | Self::Ref(_) => true,
        }
    }

    pub(crate) fn into_text(self) -> Result<Str, Error> {
        match self {
            Self::String(s) => Ok(s),
            other => other.text(),
        }
    }

    pub(crate) fn borrowed_text(&self) -> Result<std::borrow::Cow<'_, str>, Error> {
        match self {
            Self::String(s) => Ok(std::borrow::Cow::Borrowed(s)),
            Self::Number(n) if f64::from(*n as i32) == *n => {
                Ok(std::borrow::Cow::Owned((*n as i32).to_string()))
            }
            other => Ok(std::borrow::Cow::Owned(other.text()?.into())),
        }
    }

    pub(crate) fn text(&self) -> Result<Str, Error> {
        Ok(match self {
            Self::Undefined => "undefined".into(),
            Self::Null => "null".into(),
            Self::Bool(value) => value.to_string().into(),
            Self::Number(n) if f64::from(*n as i32) == *n => (*n as i32).to_string().into(),
            Self::Number(value) => value.to_js_string().into(),
            Self::BigInt(n) => n.to_string().into(),
            Self::String(value) => value.clone(),
            Self::Bytes(_) | Self::Ref(_) => {
                return Err(Error::Unsupported("object to string".into()));
            }
        })
    }

    pub(crate) fn number(&self) -> Result<f64, Error> {
        let value = match self {
            Self::Undefined => return Ok(f64::NAN),
            Self::Null => return Ok(0.0),
            Self::Bool(value) => return Ok(u8::from(*value).into()),
            Self::Number(value) => return Ok(*value),
            Self::BigInt(_) => return Err(Error::Script("cannot convert BigInt to number".into())),
            Self::String(value) => value
                .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')),
            Self::Bytes(_) | Self::Ref(_) => {
                return Err(Error::Unsupported("object to number".into()));
            }
        };
        match value {
            "" => return Ok(0.0),
            "Infinity" | "+Infinity" => return Ok(f64::INFINITY),
            "-Infinity" => return Ok(f64::NEG_INFINITY),
            _ => {}
        }
        let radix = match value.as_bytes() {
            [b'0', b'x' | b'X', ..] => 16,
            [b'0', b'o' | b'O', ..] => 8,
            [b'0', b'b' | b'B', ..] => 2,
            _ if value
                .bytes()
                .any(|b| b.is_ascii_alphabetic() && b != b'e' && b != b'E') =>
            {
                return Ok(f64::NAN);
            }
            _ => return Ok(value.parse().unwrap_or(f64::NAN)),
        };
        if value.len() == 2 {
            return Ok(f64::NAN);
        }
        Ok(value[2..]
            .chars()
            .try_fold(0.0, |n, c| {
                Some(n * radix as f64 + c.to_digit(radix)? as f64)
            })
            .unwrap_or(f64::NAN))
    }

    fn int32(&self) -> Result<i32, Error> {
        let value = self.number()?;
        if value.abs() < 2147483648.0 {
            return Ok(value as i32);
        }
        Ok((value.trunc() % 4294967296.0) as i64 as i32)
    }

    pub(crate) fn unary(self, op: UnaryOperator) -> Result<Self, Error> {
        use UnaryOperator::*;
        Ok(match op {
            UnaryPlus => Self::Number(self.number()?),
            UnaryNegation if let Self::BigInt(n) = self => Self::BigInt(
                n.checked_neg()
                    .ok_or_else(|| Error::Unsupported("BigInt overflow".into()))?
                    .into(),
            ),
            UnaryNegation => Self::Number(-self.number()?),
            LogicalNot => Self::Bool(!self.truthy()),
            BitwiseNot if let Self::BigInt(n) = self => Self::BigInt((!*n).into()),
            BitwiseNot => Self::Number((!self.int32()?).into()),
            Void => Self::Undefined,
            Typeof => Self::String(
                match self {
                    Self::Undefined => "undefined",
                    Self::Null | Self::Bytes(_) | Self::Ref(_) => "object",
                    Self::String(_) => "string",
                    Self::Number(_) => "number",
                    Self::BigInt(_) => "bigint",
                    Self::Bool(_) => "boolean",
                }
                .into(),
            ),
            Delete => return Err(Error::Unsupported("delete".into())),
        })
    }

    pub(crate) fn numeric(op: BinaryOperator, x: f64, y: f64) -> Result<Self, Error> {
        use BinaryOperator::*;
        Ok(match op {
            Addition => Self::Number(x + y),
            Subtraction => Self::Number(x - y),
            Multiplication => Self::Number(x * y),
            Division => Self::Number(x / y),
            Remainder
                if f64::from(x as u32).to_bits() == x.to_bits()
                    && f64::from(y as u32) == y
                    && y > 0.0 =>
            {
                Self::Number((x as u32 % y as u32).into())
            }
            Remainder => Self::Number(x % y),
            BitwiseOR | BitwiseAnd | BitwiseXOR | ShiftLeft | ShiftRight
                if x.abs() < 2147483648.0 && y.abs() < 2147483648.0 =>
            {
                let (x, y) = (x as i32, y as i32);
                Self::Number(f64::from(match op {
                    BitwiseOR => x | y,
                    BitwiseAnd => x & y,
                    BitwiseXOR => x ^ y,
                    ShiftLeft => x.wrapping_shl(y as u32),
                    _ => x.wrapping_shr(y as u32),
                }))
            }
            LessThan => Self::Bool(x < y),
            LessEqualThan => Self::Bool(x <= y),
            GreaterThan => Self::Bool(x > y),
            GreaterEqualThan => Self::Bool(x >= y),
            StrictEquality => Self::Bool(x == y),
            StrictInequality => Self::Bool(x != y),
            _ => return Self::Number(x).binary(op, Self::Number(y)),
        })
    }

    pub(crate) fn binary(self, op: BinaryOperator, rhs: Self) -> Result<Self, Error> {
        use BinaryOperator::*;
        use Value::*;
        if op.is_equality() {
            let equal = match (&self, &rhs) {
                (Bytes(_), Bytes(_)) => {
                    return Err(Error::Unsupported("typed array identity".into()));
                }
                _ if matches!(op, StrictEquality | StrictInequality) => self == rhs,
                (Undefined | Null, Undefined | Null) => true,
                (Undefined | Null, _) | (_, Undefined | Null) => false,
                (BigInt(_), BigInt(_)) | (Ref(_), Ref(_)) | (String(_), String(_)) => self == rhs,
                (Bytes(_), Ref(_)) | (Ref(_), Bytes(_)) => false,
                _ => self.number()? == rhs.number()?,
            };
            return Ok(Bool(equal ^ matches!(op, Inequality | StrictInequality)));
        }
        if matches!(
            op,
            LessThan | LessEqualThan | GreaterThan | GreaterEqualThan
        ) {
            let order = match (&self, &rhs) {
                (BigInt(a), BigInt(b)) => Some(a.cmp(b)),
                (String(a), String(b)) => Some(a.encode_utf16().cmp(b.encode_utf16())),
                _ => self.number()?.partial_cmp(&rhs.number()?),
            };
            return Ok(Bool(match op {
                LessThan => order == Some(Ordering::Less),
                GreaterThan => order == Some(Ordering::Greater),
                LessEqualThan => order.is_some_and(Ordering::is_le),
                _ => order.is_some_and(Ordering::is_ge),
            }));
        }
        if let (BigInt(a), BigInt(b)) = (&self, &rhs) {
            let (a, b) = (**a, **b);
            let result = match op {
                Addition => a.checked_add(b),
                Subtraction => a.checked_sub(b),
                Multiplication => a.checked_mul(b),
                Division => a.checked_div(b),
                Remainder => a.checked_rem(b),
                BitwiseOR => Some(a | b),
                BitwiseAnd => Some(a & b),
                BitwiseXOR => Some(a ^ b),
                ShiftLeft | ShiftRight => {
                    let shift = b.unsigned_abs().min(128) as u32;
                    if (op == ShiftLeft) == (b >= 0) {
                        a.checked_shl(shift).filter(|v| v >> shift == a)
                    } else {
                        Some(a >> shift.min(127))
                    }
                }
                _ => return Err(Error::Unsupported(op.as_str().into())),
            };
            return result
                .map(|n| BigInt(n.into()))
                .ok_or_else(|| Error::Script("BigInt out of range or division by zero".into()));
        }
        Ok(Number(match op {
            Addition if matches!(self, String(_)) || matches!(rhs, String(_)) => {
                let mut out = self.into_text()?;
                let rhs = rhs.borrowed_text()?;
                if !out.is_unique() {
                    let mut text = std::string::String::with_capacity(out.len() + rhs.len());
                    text.push_str(&out);
                    out = text.into();
                }
                out.make_mut().push_str(&rhs);
                return Ok(String(out));
            }
            Addition => self.number()? + rhs.number()?,
            Subtraction => self.number()? - rhs.number()?,
            Multiplication => self.number()? * rhs.number()?,
            Division => self.number()? / rhs.number()?,
            Remainder => self.number()? % rhs.number()?,
            Exponential => {
                let (x, y) = (self.number()?, rhs.number()?);
                if x.abs() == 1.0 && !y.is_finite() {
                    f64::NAN
                } else {
                    x.powf(y)
                }
            }
            BitwiseOR => (self.int32()? | rhs.int32()?).into(),
            BitwiseAnd => (self.int32()? & rhs.int32()?).into(),
            BitwiseXOR => (self.int32()? ^ rhs.int32()?).into(),
            ShiftLeft => self.int32()?.wrapping_shl(rhs.int32()? as u32).into(),
            ShiftRight => self.int32()?.wrapping_shr(rhs.int32()? as u32).into(),
            ShiftRightZeroFill => (self.int32()? as u32)
                .wrapping_shr(rhs.int32()? as u32)
                .into(),
            _ => return Err(Error::Unsupported(op.as_str().into())),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{BinaryOperator::*, Value::*};

    #[test]
    fn coercion_and_equality() {
        assert_eq!(Null.binary(Equality, Undefined).unwrap(), Bool(true));
        assert_eq!(Null.binary(Equality, Number(0.0)).unwrap(), Bool(false));
        assert_eq!(
            String(" 0x10 ".into())
                .binary(Equality, Number(16.0))
                .unwrap(),
            Bool(true)
        );
        assert_eq!(
            String("2".into())
                .binary(StrictEquality, Number(2.0))
                .unwrap(),
            Bool(false)
        );
        assert_eq!(
            Number(-0.0).binary(Addition, String("!".into())).unwrap(),
            String("0!".into())
        );
        assert_eq!(Undefined.binary(LessEqualThan, Null).unwrap(), Bool(false));
        assert_eq!(
            String("\u{10000}".into())
                .binary(LessThan, String("\u{e000}".into()))
                .unwrap(),
            Bool(true)
        );
    }

    #[test]
    fn shifts_wrap_to_32_bits() {
        assert_eq!(
            Number(-1.0)
                .binary(ShiftRightZeroFill, Number(32.0))
                .unwrap(),
            Number(4294967295.0)
        );
        assert_eq!(
            Number(4294967297.0)
                .binary(ShiftLeft, Number(-1.0))
                .unwrap(),
            Number(-2147483648.0)
        );
    }
}
