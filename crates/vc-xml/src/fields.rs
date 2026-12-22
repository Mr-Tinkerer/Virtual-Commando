// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Macros that turn a list of paths into typed getters and setters.

/// A type with accessors for an element. The coverage tool compares these
/// lists with libvirt's schemas.
#[derive(Clone, Copy, Debug)]
pub struct Coverage {
    /// Where the element is, such as `domain/devices/disk`.
    pub at: &'static str,
    /// Paths relative to it, as in `Element::get`.
    pub paths: &'static [&'static str],
}

/// One getter for a field. See `document!` for the kinds.
macro_rules! getter {
    ($(#[$doc:meta])* $get:ident, str, $path:literal) => {
        $(#[$doc])*
        pub fn $get(&self) -> Option<&str> {
            self.element().get($path)
        }
    };
    ($(#[$doc:meta])* $get:ident, yes_no, $path:literal) => {
        $(#[$doc])*
        pub fn $get(&self) -> Option<bool> {
            self.element().get($path).map(|value| value == "yes")
        }
    };
    ($(#[$doc:meta])* $get:ident, on_off, $path:literal) => {
        $(#[$doc])*
        pub fn $get(&self) -> Option<bool> {
            self.element().get($path).map(|value| value == "on")
        }
    };
    ($(#[$doc:meta])* $get:ident, flag, $path:literal) => {
        $(#[$doc])*
        pub fn $get(&self) -> bool {
            self.element().find($path).is_some()
        }
    };
    ($(#[$doc:meta])* $get:ident, (size $unit:literal), $path:literal) => {
        $(#[$doc])*
        ///
        /// In bytes.
        pub fn $get(&self) -> Option<u64> {
            $crate::value::read_size(self.element().find($path)?, $unit)
        }
    };
    ($(#[$doc:meta])* $get:ident, [$type:ty], $path:literal) => {
        $(#[$doc])*
        pub fn $get(&self) -> Option<$type> {
            $crate::value::Value::from_xml(self.element().get($path)?)
        }
    };
}

macro_rules! setter {
    ($set:ident, str, $path:literal) => {
        pub fn $set(&mut self, value: Option<&str>) {
            self.element_mut().set($path, value);
        }
    };
    ($set:ident, yes_no, $path:literal) => {
        pub fn $set(&mut self, value: Option<bool>) {
            let value = value.map(|value| if value { "yes" } else { "no" });
            self.element_mut().set($path, value);
        }
    };
    ($set:ident, on_off, $path:literal) => {
        pub fn $set(&mut self, value: Option<bool>) {
            let value = value.map(|value| if value { "on" } else { "off" });
            self.element_mut().set($path, value);
        }
    };
    ($set:ident, flag, $path:literal) => {
        pub fn $set(&mut self, value: bool) {
            if value {
                self.element_mut().find_or_add($path);
            } else {
                self.element_mut().remove($path);
            }
        }
    };
    ($set:ident, (size $unit:literal), $path:literal) => {
        pub fn $set(&mut self, bytes: u64) {
            let element = self.element_mut().find_or_add($path);
            $crate::value::write_size(element, bytes, $unit);
        }
    };
    ($set:ident, [$type:ty], $path:literal) => {
        pub fn $set(&mut self, value: Option<$type>) {
            let value = value.map(|value| $crate::value::Value::to_xml(&value));
            self.element_mut().set($path, value.as_deref());
        }
    };
}

/// Accessors for an element that is part of a larger document.
///
/// ```text
/// element! {
///     /// Documentation
///     Disk at "domain/devices/disk";
///     name / set_name: kind "path";
/// }
/// ```
///
/// The kinds are `str`, `yes_no`, `on_off`, `flag` (an empty element that is
/// there or not), `(size "unit")` and `[Type]` for any `Value`. Reading gives
/// `None` when the setting is missing, and writing `None` removes it.
/// `also` lists the paths that hand-written accessors cover.
macro_rules! element {
    (
        $(#[$meta:meta])*
        $name:ident at $at:literal $(also $($also:literal)*)?;
        $($(#[$doc:meta])* $get:ident / $set:ident: $kind:tt $path:literal;)*
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name<E>(pub E);

        impl $name<()> {
            pub const COVERAGE: $crate::Coverage = $crate::Coverage {
                at: $at,
                paths: &[$($path,)* $($($also,)*)?],
            };
        }

        impl<E: std::borrow::Borrow<$crate::Element>> $name<E> {
            pub fn element(&self) -> &$crate::Element {
                self.0.borrow()
            }

            $($crate::fields::getter!($(#[$doc])* $get, $kind, $path);)*
        }

        impl<E: std::borrow::BorrowMut<$crate::Element>> $name<E> {
            pub fn element_mut(&mut self) -> &mut $crate::Element {
                self.0.borrow_mut()
            }

            $($crate::fields::setter!($set, $kind, $path);)*
        }
    };
}

/// Accessors for a whole document.
macro_rules! document {
    (
        $(#[$meta:meta])*
        $name:ident root $root:literal $(also $($also:literal)*)?;
        $($(#[$doc:meta])* $get:ident / $set:ident: $kind:tt $path:literal;)*
    ) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name($crate::Document);

        impl $name {
            pub const COVERAGE: $crate::Coverage = $crate::Coverage {
                at: $root,
                paths: &[$($path,)* $($($also,)*)?],
            };

            pub fn parse(xml: impl AsRef<str>) -> Result<Self, $crate::XmlError> {
                let document = $crate::Document::parse(xml.as_ref())?;
                if document.root().name() != $root {
                    return Err($crate::tree::invalid(concat!("expected <", $root, ">")));
                }
                Ok(Self(document))
            }

            pub fn xml(&self) -> String {
                self.0.to_string()
            }

            pub fn element(&self) -> &$crate::Element {
                self.0.root()
            }

            pub fn element_mut(&mut self) -> &mut $crate::Element {
                self.0.root_mut()
            }

            $($crate::fields::getter!($(#[$doc])* $get, $kind, $path);)*
            $($crate::fields::setter!($set, $kind, $path);)*
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}({:?})", stringify!($name), self.element().get("name"))
            }
        }
    };
}

pub(crate) use {document, element, getter, setter};
