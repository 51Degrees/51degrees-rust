/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! Typed handles for strongly-typed element-data access.
//!
//! [`TypedKey<T>`] is the no-reflection replacement for the C# pattern of
//! looking up element data by `Type` and testing it with `IsAssignableFrom`.
//! The Rust type identity travels at compile time inside the `TypedKey<T>`,
//! and [`crate::FlowData::get`] uses an `Any` downcast to recover the concrete
//! `T`, or, for a key made with [`TypedKey::with_read`], gives the data as a
//! trait that several concrete types implement. This realises mechanism 2 of
//! the
//! [access-to-results specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/access-to-results.md#accessing-results)
//! ("get element data by supplying the type") without any runtime reflection.

use std::fmt;

use crate::element_data::ElementData;

/// A compile-time-typed handle to a piece of element data.
///
/// A `TypedKey<T>` pairs the string data key used to store the element data in
/// [`crate::FlowData`] with the type `T` it is read as. Each concrete flow
/// element exposes one for its own data through its own inherent API
/// (typically an associated `const`), and callers pass it to
/// [`crate::FlowData::get`] to retrieve the data already as `&T` with no
/// casting on their side.
///
/// A key made with [`TypedKey::new`] reads data of the concrete type `T`. A
/// key made with [`TypedKey::with_read`] reads data of any type its function
/// accepts, as a `T` that can be a trait object, as the specification's
/// `flowData.Get<IDeviceData>()` reads either engine's data by the interface
/// both implement.
///
/// The `name` is a `&'static str` because data keys are fixed at compile time,
/// which keeps the key cheap to copy and avoids any allocation.
pub struct TypedKey<T: ?Sized + 'static> {
    name: &'static str,
    read: fn(&dyn ElementData) -> Option<&T>,
}

impl<T: ElementData> TypedKey<T> {
    /// Create a new typed key for the given data key string, which reads
    /// data of the concrete type `T`.
    ///
    /// This is `const` so a flow element can declare its key as an associated
    /// constant.
    pub const fn new(name: &'static str) -> Self {
        TypedKey {
            name,
            read: downcast::<T>,
        }
    }
}

impl<T: ?Sized + 'static> TypedKey<T> {
    /// Create a typed key for the given data key string, which reads the
    /// data stored under it as a `T` through `read`, giving `None` for data
    /// `read` does not accept.
    ///
    /// This is for a `T` that data of several concrete types can be read
    /// as, such as a trait they all implement. [`crate::FlowData::get`] and
    /// [`crate::FlowData::get_unchecked`] read through `read`. Writing,
    /// through [`crate::FlowData::get_or_add`], needs a key for the concrete
    /// type, made with [`TypedKey::new`].
    ///
    /// ```
    /// # use fiftyone_pipeline_core::{ElementData, MapElementData, PropertyValue, TypedKey};
    /// /// Read by every type that gives a greeting.
    /// trait Greeting: ElementData {
    ///     fn greeting(&self) -> String;
    /// }
    ///
    /// impl Greeting for MapElementData {
    ///     fn greeting(&self) -> String {
    ///         self.get_value("greeting")
    ///             .and_then(PropertyValue::as_str)
    ///             .unwrap_or_default()
    ///             .to_owned()
    ///     }
    /// }
    ///
    /// /// Reads `MapElementData`, and any other type that gives a greeting.
    /// fn greeting(data: &dyn ElementData) -> Option<&dyn Greeting> {
    ///     data.as_any()
    ///         .downcast_ref::<MapElementData>()
    ///         .map(|data| data as &dyn Greeting)
    /// }
    ///
    /// const GREETING_KEY: TypedKey<dyn Greeting> = TypedKey::with_read("greeting", greeting);
    ///
    /// let data = MapElementData::new().set("greeting", "Hello");
    /// assert_eq!(GREETING_KEY.read(&data).unwrap().greeting(), "Hello");
    /// ```
    pub const fn with_read(name: &'static str, read: fn(&dyn ElementData) -> Option<&T>) -> Self {
        TypedKey { name, read }
    }

    /// The string data key that this typed key refers to.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// The element data `data` as a `T`, or `None` when this key does not
    /// read data of its type.
    pub fn read<'a>(&self, data: &'a dyn ElementData) -> Option<&'a T> {
        (self.read)(data)
    }
}

/// `data` as the concrete type `T`.
fn downcast<T: ElementData>(data: &dyn ElementData) -> Option<&T> {
    data.as_any().downcast_ref::<T>()
}

// Derived `Clone`, `Copy` and `Debug` would require `T` to implement them,
// even though no `T` value is ever stored. Implement them by hand so a
// `TypedKey` is always copyable regardless of `T`.
impl<T: ?Sized + 'static> Clone for TypedKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: ?Sized + 'static> Copy for TypedKey<T> {}

impl<T: ?Sized + 'static> fmt::Debug for TypedKey<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedKey")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
