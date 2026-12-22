// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::tree::Element;

/// Something that is stored as text in one attribute or element.
pub trait Value: Sized {
    /// `None` when the text does not make sense.
    fn from_xml(text: &str) -> Option<Self>;
    fn to_xml(&self) -> String;
}

macro_rules! numbers {
    ($($type:ty)*) => {
        $(impl Value for $type {
            fn from_xml(text: &str) -> Option<Self> {
                text.trim().parse().ok()
            }

            fn to_xml(&self) -> String {
                self.to_string()
            }
        })*
    };
}

numbers!(i32 u32 u64);

/// Defines an enum for one of libvirt's lists of fixed values. A value that is
/// not in the list, such as one from a newer libvirt, becomes `Other`.
macro_rules! values {
    ($($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident = $text:literal,)* })*) => {
        $(
            $(#[$meta])*
            #[derive(Clone, Debug, PartialEq, Eq, Hash)]
            pub enum $name {
                $($(#[$variant_meta])* $variant,)*
                Other(String),
            }

            impl $name {
                /// Every value this version knows.
                pub const KNOWN: &[Self] = &[$(Self::$variant,)*];

                pub fn as_str(&self) -> &str {
                    match self {
                        $(Self::$variant => $text,)*
                        Self::Other(text) => text,
                    }
                }
            }

            impl From<&str> for $name {
                fn from(text: &str) -> Self {
                    match text {
                        $($text => Self::$variant,)*
                        _ => Self::Other(text.into()),
                    }
                }
            }

            impl std::fmt::Display for $name {
                fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str(self.as_str())
                }
            }

            impl $crate::value::Value for $name {
                fn from_xml(text: &str) -> Option<Self> {
                    Some(text.into())
                }

                fn to_xml(&self) -> String {
                    self.as_str().into()
                }
            }
        )*
    };
}
pub(crate) use values;

/// How many bytes a libvirt size unit stands for.
fn unit_size(unit: &str) -> Option<u64> {
    let unit = unit.trim();
    if matches!(unit, "b" | "byte" | "bytes") {
        return Some(1);
    }
    let mut letters = unit.chars();
    let power = match letters.next()?.to_ascii_lowercase() {
        'k' => 1,
        'm' => 2,
        'g' => 3,
        't' => 4,
        'p' => 5,
        'e' => 6,
        _ => return None,
    };
    match letters.as_str() {
        "" | "iB" => Some(1024_u64.pow(power)),
        "B" => Some(1000_u64.pow(power)),
        _ => None,
    }
}

/// Reads a size such as `<memory unit='MiB'>64</memory>` in bytes.
/// `default` is the unit when there is none.
pub(crate) fn read_size(element: &Element, default: &str) -> Option<u64> {
    let number: u64 = element.text().trim().parse().ok()?;
    let unit = element.attribute("unit").unwrap_or(default);
    number.checked_mul(unit_size(unit)?)
}

/// Writes a size in the element's own unit if that is exact, and in `default`
/// rounded up otherwise.
pub(crate) fn write_size(element: &mut Element, bytes: u64, default: &str) {
    if read_size(element, default) == Some(bytes) {
        return;
    }
    let unit = element
        .attribute("unit")
        .filter(|unit| unit_size(unit).is_some_and(|size| bytes.is_multiple_of(size)))
        .unwrap_or(default)
        .to_owned();
    let size = unit_size(&unit).unwrap_or(1);
    element.set_attribute("unit", &unit);
    element.set_text(&bytes.div_ceil(size).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    values! {
        Fruit {
            Apple = "apple",
        }
    }

    #[test]
    fn unknown_values_survive() {
        assert_eq!(Fruit::from("apple"), Fruit::Apple);
        assert_eq!(Fruit::from("kiwi").as_str(), "kiwi");
        assert_eq!(Fruit::KNOWN, [Fruit::Apple]);
    }

    #[test]
    fn sizes_use_libvirts_units() {
        let size = |unit: &str| {
            let element = Element::new("memory").with("@unit", unit).with("", "3");
            read_size(&element, "KiB")
        };
        assert_eq!(size("KiB"), Some(3 << 10));
        assert_eq!(size("k"), Some(3 << 10));
        assert_eq!(size("KB"), Some(3000));
        assert_eq!(size("G"), Some(3 << 30));
        assert_eq!(size("bytes"), Some(3));
        assert_eq!(size("parsec"), None);
        let no_unit = Element::new("memory").with("", "2");
        assert_eq!(read_size(&no_unit, "KiB"), Some(2048));
        let huge = Element::new("memory").with("", &u64::MAX.to_string());
        assert_eq!(read_size(&huge, "KiB"), None);
    }

    #[test]
    fn sizes_keep_their_unit_when_it_is_exact() {
        let mut element = Element::new("memory").with("@unit", "GiB").with("", "1");
        write_size(&mut element, 2 << 30, "KiB");
        assert_eq!(element.to_string(), "<memory unit='GiB'>2</memory>");
        write_size(&mut element, (1 << 20) + 1, "KiB");
        assert_eq!(element.to_string(), "<memory unit='KiB'>1025</memory>");
    }
}
