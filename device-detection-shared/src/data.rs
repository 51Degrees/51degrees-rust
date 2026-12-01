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

//! The shared device-data interface and its concrete backing.
//!
//! [`DeviceData`](crate::DeviceData) is the typed view of a device-detection
//! result. [`DeviceDataBase`] is the concrete type the on-premise engine
//! populates and [`DeviceDataCloud`] the one the cloud engine populates.
//! [`DEVICE_DATA_KEY`] reads either as `&dyn DeviceData`, so callers read the
//! result the same way regardless of which engine ran. See the
//! [crate documentation](crate) for how this keeps the engines
//! interface-compatible.

use std::any::Any;
use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::fmt;

use fiftyone_pipeline_core::{
    ElementData, MapElementData, NoValueError, PropertyMetaData, PropertyValue, PropertyValueType,
    TypedKey,
};
use fiftyone_pipeline_engines::{
    AspectData, AspectDataBase, AspectPropertyMetaData, AspectPropertyValue, ProvidesValuesAsString,
};

use crate::device_data::GENERATED_PROPERTY_TYPES;
use crate::DeviceData;

/// The string data key device detection stores its element data under.
///
/// The element data key is `"device"`. The on-premise and cloud Rust
/// engines MUST use this same key so their results land in the same slot.
pub const DEVICE_ELEMENT_DATA_KEY: &str = "device";

/// The typed handle used to read device data from a flow data, whichever
/// engine gave it.
///
/// Pass this to
/// [`FlowData::get`](fiftyone_pipeline_core::FlowData::get) to read the
/// device result as `&dyn DeviceData`, the trait the on-premise engine's
/// [`DeviceDataBase`] and the cloud engine's [`DeviceDataCloud`] both
/// implement, as the specification reads it with
/// `flowData.Get<IDeviceData>()`. The key string is
/// [`DEVICE_ELEMENT_DATA_KEY`].
///
/// The reads by name of both types, such as
/// [`DeviceDataBase::string_property`], and
/// [`DeviceDataBase::values_as_string`], are on `dyn DeviceData` too. To read
/// the concrete type, use the engine's own key, such as
/// `DeviceDetectionOnPremiseEngine::DATA_KEY`, or downcast it through
/// [`ElementData::as_any`]. An engine creates its data exactly once with
/// [`FlowData::get_or_add`](fiftyone_pipeline_core::FlowData::get_or_add)
/// and a key for its own type, such as
/// `TypedKey::<DeviceDataBase>::new(DEVICE_ELEMENT_DATA_KEY)`.
///
/// ```
/// use fiftyone_device_detection_shared::{DeviceData, DeviceDataBase, DEVICE_DATA_KEY};
///
/// let on_premise = DeviceDataBase::new().set("IsMobile", true);
/// let device: &dyn DeviceData = DEVICE_DATA_KEY.read(&on_premise).unwrap();
/// assert!(*device.is_mobile().value().unwrap());
/// assert!(device.as_any().downcast_ref::<DeviceDataBase>().is_some());
/// ```
pub const DEVICE_DATA_KEY: TypedKey<dyn DeviceData> =
    TypedKey::with_read(DEVICE_ELEMENT_DATA_KEY, device_data);

/// `data` as device data, when it is a [`DeviceDataCloud`] or a
/// [`DeviceDataBase`].
fn device_data(data: &dyn ElementData) -> Option<&dyn DeviceData> {
    let data = data.as_any();
    match data.downcast_ref::<DeviceDataCloud>() {
        Some(cloud) => Some(cloud),
        None => data
            .downcast_ref::<DeviceDataBase>()
            .map(|on_premise| on_premise as &dyn DeviceData),
    }
}

/// The explanation a typed accessor gives for a property with no value, when
/// the engine gave no reason it is missing.
///
/// A property that
/// the engine did not populate surfaces as an
/// [`AspectPropertyValue::NoValue`](fiftyone_pipeline_engines::AspectPropertyValue::NoValue)
/// carrying a message rather than a hard error.
const ABSENT_MESSAGE: &str = "The property was not present in the device data.";

/// The explanation used when a property is present but stored as a value of an
/// unexpected type for the requested accessor.
const WRONG_TYPE_MESSAGE: &str =
    "The property was present but its stored value did not match the requested type.";

/// Reads the properties of one detection from its native results when they are
/// requested.
///
/// An on-premise engine gives its [`DeviceDataBase`] a reader rather than a copy
/// of every value, so a caller that reads one property does not pay to read the
/// others.
///
/// A reader is `Send` but need not be `Sync`, because one that reads a results
/// instance is not safe to use from several threads at once, so the compiler
/// refuses code that shares one across threads.
pub trait DevicePropertyReader: Send {
    /// The lowercase names of the properties this reader can read. A property
    /// is identified by its position in this list.
    fn property_names(&self) -> &[String];

    /// The position of the property with the given lowercase name, or `None`
    /// when this reader cannot read it.
    fn position(&self, name: &str) -> Option<usize>;

    /// Read the property at `position`. `Ok(None)` when it has no value, and
    /// `Err` with a message when the read fails.
    fn read_property(&self, position: usize) -> Result<Option<PropertyValue>, String>;

    /// Read the property at `position` as [`Self::read_property`] does, with
    /// the reason it has no value. `Ok(Err(reason))` when it has none, where
    /// `reason` is [`None`] when the reader gives none and the data then
    /// gives its own. The data reads each property through this.
    fn read_property_with_reason(
        &self,
        position: usize,
    ) -> Result<Result<PropertyValue, Option<String>>, String> {
        self.read_property(position).map(|value| value.ok_or(None))
    }

    /// The position of the property each typed accessor reads, by the
    /// accessor's slot in [`TYPED_PROPERTY_NAMES`](crate::TYPED_PROPERTY_NAMES),
    /// resolved once when the reader's data set loaded, with `None` for a
    /// property the reader cannot read. A reader that resolves none gives
    /// `None`, and each typed read then looks its name up.
    fn typed_positions(&self) -> Option<&[Option<usize>]> {
        None
    }

    /// Whether the reader holds each value as the string the data stores
    /// and parses it into the property's type, so that
    /// [`Self::read_stored_string`] can give the string. `false` by default.
    fn holds_values_as_strings(&self) -> bool {
        false
    }

    /// Read the property at `position` as the string the data stores,
    /// before it is parsed, with the reason it has none as
    /// [`Self::read_property_with_reason`] gives it. `None` when the reader
    /// does not hold the property as a string, which is every property by
    /// default.
    fn read_stored_string(&self, _position: usize) -> Option<StoredOutcome> {
        None
    }
}

/// The outcome of reading one property, as
/// [`DevicePropertyReader::read_property_with_reason`] gives it.
type ReadOutcome = Result<Result<PropertyValue, Option<String>>, String>;

/// The outcome of reading one property's stored string, as
/// [`DevicePropertyReader::read_stored_string`] gives it. `Ok(Err(reason))`
/// when the property has no value, and `Err` with a message when the read
/// fails.
pub type StoredOutcome = Result<Result<String, Option<String>>, String>;

/// The values a [`DevicePropertyReader`] has read, so each property is read at
/// most once.
struct DeferredValues {
    reader: Box<dyn DevicePropertyReader>,
    /// The outcome of each read so far, by position in the reader's names.
    /// Empty until the first read. No lock is taken.
    read: UnsafeCell<Vec<Option<ReadOutcome>>>,
}

impl DeferredValues {
    /// The position of a property in the reader's names, or `None` when the
    /// reader cannot read it.
    fn position(&self, name: &str) -> Option<usize> {
        match self.reader.position(name) {
            Some(position) => Some(position),
            None if needs_lowercase(name) => self.reader.position(&name.to_lowercase()),
            None => None,
        }
    }

    /// The outcome of reading the property at `position`, read on its first
    /// request.
    fn outcome<'a>(
        &self,
        read: &'a mut Vec<Option<ReadOutcome>>,
        position: usize,
    ) -> &'a ReadOutcome {
        if read.is_empty() {
            read.resize(self.reader.property_names().len(), None);
        }
        read[position].get_or_insert_with(|| self.reader.read_property_with_reason(position))
    }

    /// The position of a property the reader can read, or `None` when it
    /// cannot.
    fn readable(&self, name: &str) -> Option<usize> {
        self.position(name)
            .filter(|position| *position < self.reader.property_names().len())
    }

    /// The value of the property a typed accessor reads, by the accessor's
    /// slot, read on its first request, or `None` when the reader resolved no
    /// position for the slot.
    fn get_at(&self, slot: usize) -> Option<ReadOutcome> {
        let position = (*self.reader.typed_positions()?.get(slot)?)?;
        if position >= self.reader.property_names().len() {
            return None;
        }
        // Safety: the values are not `Sync`, so only one thread reaches them,
        // and no reference into them outlives this call.
        let read = unsafe { &mut *self.read.get() };
        Some(self.outcome(read, position).clone())
    }

    /// The value of a property, read on its first request, or `None` when the
    /// reader cannot read it.
    fn get(&self, name: &str) -> Option<ReadOutcome> {
        let position = self.readable(name)?;
        // Safety: the values are not `Sync`, so only one thread reaches them,
        // and no reference into them outlives this call.
        let read = unsafe { &mut *self.read.get() };
        Some(self.outcome(read, position).clone())
    }

    /// The lowercase names of every property the reader holds, with or
    /// without a value. Nothing is read.
    fn keys(&self) -> Vec<String> {
        self.reader.property_names().to_vec()
    }

    /// The stored string of a property, or `None` when the reader cannot
    /// read it or does not hold it as a string. It is read each time it is
    /// asked for, and the parsed values are left as they are.
    fn stored_string(&self, name: &str) -> Option<StoredOutcome> {
        let position = self.readable(name)?;
        self.reader.read_stored_string(position)
    }
}

impl Clone for DeferredValues {
    /// Read every property the reader holds, so the clone answers from those
    /// outcomes and shares nothing with this data. A reader is not `Clone`,
    /// and two values sharing one would not be `Send`.
    fn clone(&self) -> Self {
        let names = self.reader.property_names();
        // Safety: the values are not `Sync`, so only one thread reaches them,
        // and no reference into them outlives this call.
        let read = unsafe { &mut *self.read.get() };
        let outcomes = (0..names.len())
            .map(|position| self.outcome(read, position).clone())
            .collect();
        DeferredValues {
            reader: Box::new(ReadOutcomes {
                positions: names
                    .iter()
                    .enumerate()
                    .map(|(position, name)| (name.clone(), position))
                    .collect(),
                names: names.to_vec(),
                typed: self.reader.typed_positions().map(<[_]>::to_vec),
                outcomes,
            }),
            read: UnsafeCell::new(Vec::new()),
        }
    }
}

/// A reader that gives the outcomes another reader gave, for a clone.
struct ReadOutcomes {
    names: Vec<String>,
    positions: HashMap<String, usize>,
    typed: Option<Vec<Option<usize>>>,
    outcomes: Vec<ReadOutcome>,
}

impl DevicePropertyReader for ReadOutcomes {
    fn property_names(&self) -> &[String] {
        &self.names
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.positions.get(name).copied()
    }

    fn read_property(&self, position: usize) -> Result<Option<PropertyValue>, String> {
        self.read_property_with_reason(position)
            .map(|outcome| outcome.ok())
    }

    fn read_property_with_reason(&self, position: usize) -> ReadOutcome {
        self.outcomes[position].clone()
    }

    fn typed_positions(&self) -> Option<&[Option<usize>]> {
        self.typed.as_deref()
    }
}

/// Whether a property name has letters that lowercasing would change.
fn needs_lowercase(name: &str) -> bool {
    !name.is_ascii() || name.bytes().any(|byte| byte.is_ascii_uppercase())
}

impl fmt::Debug for DeferredValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Safety: the values are not `Sync`, so only one thread reaches them,
        // and nothing writes them while this reads.
        let read = unsafe { &*self.read.get() };
        let read: Vec<(&String, &ReadOutcome)> = self
            .reader
            .property_names()
            .iter()
            .zip(read.iter())
            .filter_map(|(name, outcome)| outcome.as_ref().map(|outcome| (name, outcome)))
            .collect();
        f.debug_struct("DeferredValues")
            .field("read", &read)
            .finish_non_exhaustive()
    }
}

/// Where a property's value came from when it was looked up.
enum Lookup {
    /// The value, from the bag or the reader.
    Found(PropertyValue),
    /// No value, with the bag's explanation.
    Absent(NoValueError),
    /// Held with no value, with the message set for it or the reason the
    /// reader gave.
    NoValue(String),
    /// The data does not hold the property, with the reason it is missing.
    Missing(String),
    /// The reader failed to read the value, with its message.
    Failed(String),
}

/// The values device data holds itself: those set on it directly and those
/// held with no value. [`DeviceDataBase`] and [`DeviceDataCloud`] each hold
/// one, and each read is given the values of the reader as well, which only
/// a [`DeviceDataBase`] can have.
#[derive(Debug, Clone)]
struct HeldValues {
    base: AspectDataBase,
    /// The message of each property held with no value, as a string under
    /// the property's name, in the order the properties were added.
    no_values: MapElementData,
    /// For each property in `no_values`, in the same order, how many names
    /// the bag held when the property was added, so that `keys` lists it
    /// among the bag's names where it was added.
    no_value_places: Vec<usize>,
    /// The name of the data's type, which the warning for a read of a
    /// missing property gives.
    type_name: &'static str,
}

impl HeldValues {
    fn new(base: AspectDataBase, type_name: &'static str) -> Self {
        HeldValues {
            base,
            no_values: MapElementData::new(),
            no_value_places: Vec::new(),
            type_name,
        }
    }

    /// Look a property up in the bag, then among the properties held with no
    /// value, then through the reader if there is one.
    fn lookup(&self, name: &str, deferred: Option<&DeferredValues>) -> Lookup {
        if let Some(value) = self.base.values().get_value(name) {
            return Lookup::Found(value.clone());
        }
        if let Some(message) = self.no_value_message(name) {
            return Lookup::NoValue(message.to_owned());
        }
        match deferred.and_then(|deferred| deferred.get(name)) {
            Some(outcome) => self.lookup_outcome(outcome, name),
            // Neither the bag nor the reader holds the property.
            None => match self.base.missing_property(name, self.type_name) {
                Some(missing) => Lookup::Missing(missing.description),
                None => self.absent(name),
            },
        }
    }

    /// What a read through the reader gave. A property the reader holds with
    /// no value for this detection carries the reader's reason, or the bag's
    /// own explanation when the reader gives none.
    fn lookup_outcome(&self, outcome: ReadOutcome, name: &str) -> Lookup {
        match outcome {
            Ok(Ok(value)) => Lookup::Found(value),
            Ok(Err(Some(reason))) => Lookup::NoValue(reason),
            Ok(Err(None)) => self.absent(name),
            Err(message) => Lookup::Failed(message),
        }
    }

    /// Look up the property a typed accessor reads, by the accessor's slot
    /// and the property's name. With nothing in the bag and nothing held with
    /// no value, the reader reads it at the position it resolved for the
    /// slot, so no name is looked up. Otherwise, or when the reader resolved
    /// no position, it is looked up by name as [`Self::lookup`] does.
    fn lookup_at(&self, slot: usize, name: &str, deferred: Option<&DeferredValues>) -> Lookup {
        if self.base.values().is_empty() && self.no_values.is_empty() {
            if let Some(outcome) = deferred.and_then(|deferred| deferred.get_at(slot)) {
                return self.lookup_outcome(outcome, name);
            }
        }
        self.lookup(name, deferred)
    }

    /// The message of a property held with no value.
    fn no_value_message(&self, name: &str) -> Option<&str> {
        self.no_values
            .get_value(name)
            .and_then(PropertyValue::as_str)
    }

    /// Whether the bag, the properties held with no value or the reader hold
    /// a property.
    fn holds(&self, name: &str, deferred: Option<&DeferredValues>) -> bool {
        self.base.values().get_value(name).is_some()
            || self.no_values.get_value(name).is_some()
            || deferred.is_some_and(|deferred| deferred.readable(name).is_some())
    }

    /// The bag's own explanation of a property it has no value for.
    fn absent(&self, name: &str) -> Lookup {
        match self.base.values().get(name) {
            Ok(value) => Lookup::Found(value),
            Err(absent) => Lookup::Absent(absent),
        }
    }

    /// Convert a looked-up value to a typed value, explaining a no-value.
    /// Inlined so that a read by name costs no more for sharing this with a
    /// read at a slot.
    #[inline]
    fn converted<T>(
        lookup: Lookup,
        convert: impl FnOnce(PropertyValue) -> Option<T>,
    ) -> AspectPropertyValue<T> {
        match lookup {
            Lookup::Found(value) => match convert(value) {
                Some(typed) => AspectPropertyValue::new(typed),
                None => AspectPropertyValue::no_value(WRONG_TYPE_MESSAGE),
            },
            Lookup::Absent(_) => AspectPropertyValue::no_value(ABSENT_MESSAGE),
            Lookup::NoValue(message) | Lookup::Missing(message) | Lookup::Failed(message) => {
                AspectPropertyValue::no_value(message)
            }
        }
    }

    /// Hold a property with no value, as
    /// [`DeviceDataBase::insert_no_value`] describes.
    fn insert_no_value(&mut self, name: impl AsRef<str>, message: impl Into<String>) {
        if self.no_values.get_value(name.as_ref()).is_none() {
            self.no_value_places.push(self.base.values().len());
        }
        self.no_values
            .insert(name, PropertyValue::String(message.into()));
    }

    /// The value of a property, as [`ElementData::get`] gives it.
    fn get(
        &self,
        name: &str,
        deferred: Option<&DeferredValues>,
    ) -> Result<PropertyValue, NoValueError> {
        match self.lookup(name, deferred) {
            Lookup::Found(value) => Ok(value),
            Lookup::Absent(absent) => Err(absent),
            Lookup::NoValue(message) | Lookup::Missing(message) | Lookup::Failed(message) => {
                Err(NoValueError::new(message))
            }
        }
    }

    /// Whether the data holds a property, as [`ElementData::has_property`]
    /// answers it.
    fn has_property(&self, name: &str, deferred: Option<&DeferredValues>) -> bool {
        !self.base.knows_missing_properties() || self.holds(name, deferred)
    }

    /// The names of the properties, as [`ElementData::keys`] lists them.
    fn keys(&self, deferred: Option<&DeferredValues>) -> Vec<String> {
        let bag = self.base.keys();
        let mut keys = Vec::with_capacity(bag.len() + self.no_value_places.len());
        let mut listed = 0;
        for (name, &place) in self.no_values.keys().into_iter().zip(&self.no_value_places) {
            // The bag only grows, so each place is at least the one before
            // and at most the bag's length.
            let place = place.clamp(listed, bag.len());
            keys.extend_from_slice(&bag[listed..place]);
            listed = place;
            if self.base.values().get_value(&name).is_none() {
                keys.push(name);
            }
        }
        keys.extend_from_slice(&bag[listed..]);
        if let Some(deferred) = deferred {
            // The reader's names are distinct, so only the few names set
            // directly can repeat one of them.
            let set_directly = keys.len();
            for name in deferred.keys() {
                if !keys[..set_directly].contains(&name) {
                    keys.push(name);
                }
            }
        }
        keys
    }
}

// The strongly-typed `DeviceData` read trait and its `impl` are generated
// from the common metadata by the 51Degrees PropertyGenerator tool and live
// in the `crate::device_data` module. The `impl` is for every type that
// implements `sealed::AccessorReads`, being `DeviceDataBase` and
// `DeviceDataCloud`, and each generated accessor calls one of the getters at
// a typed accessor's slot below (`string_property_at`, `bool_property_at`,
// `integer_property_at`, `double_property_at`, `string_list_property_at`).
pub(crate) mod sealed {
    use fiftyone_pipeline_engines::{AspectData, AspectPropertyValue};

    /// The reads the generated `DeviceData` accessors make, each at its
    /// accessor's slot. Only the device data types of this crate implement
    /// it.
    pub trait AccessorReads: AspectData {
        /// As `DeviceDataBase::string_property_at`.
        fn string_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<String>;
        /// As `DeviceDataBase::bool_property_at`.
        fn bool_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<bool>;
        /// As `DeviceDataBase::integer_property_at`.
        fn integer_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<i64>;
        /// As `DeviceDataBase::double_property_at`.
        fn double_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<f64>;
        /// As `DeviceDataBase::string_list_property_at`.
        fn string_list_property_at(
            &self,
            slot: usize,
            name: &str,
        ) -> AspectPropertyValue<Vec<String>>;
    }
}

/// The methods [`DeviceDataBase`] and [`DeviceDataCloud`] share, for a type
/// that holds its values in a `values` field and gives the values of its
/// reader, if it has one, from a `deferred` method.
macro_rules! shared_device_data {
    ($name:ident) => {
        impl $name {
            /// Set a property value, overwriting any existing value for that
            /// name, and return `self` for chaining during construction. The
            /// name is matched case-insensitively. Delegates to
            /// [`AspectDataBase::insert`].
            pub fn set(mut self, name: impl AsRef<str>, value: impl Into<PropertyValue>) -> Self {
                self.values.base.insert(name, value);
                self
            }

            /// Insert a property value by mutable reference (for use after
            /// the data has been created), overwriting any existing value for
            /// that name. Delegates to [`AspectDataBase::insert`].
            pub fn insert(&mut self, name: impl AsRef<str>, value: impl Into<PropertyValue>) {
                self.values.base.insert(name, value);
            }

            /// Hold a property with no value, with the message that says why,
            /// as a cloud engine does for a property the response gives as
            /// null.
            ///
            /// The typed accessor then gives a no-value carrying `message`,
            /// and [`ElementData::get`] fails with it. The data holds the
            /// property, so nothing is logged and no missing property reason
            /// is given. A value set for the same name takes precedence. The
            /// name is matched case-insensitively.
            pub fn insert_no_value(&mut self, name: impl AsRef<str>, message: impl Into<String>) {
                self.values.insert_no_value(name, message);
            }

            /// Mark this data as having been served from a cache hit.
            /// Delegates to [`AspectDataBase::set_cache_hit`].
            pub fn set_cache_hit(&mut self) {
                self.values.base.set_cache_hit();
            }

            /// Borrow the wrapped [`AspectDataBase`], which holds the values
            /// set on this data directly. Values a reader supplies and
            /// properties held with no value are not in it, so read through
            /// [`ElementData`] or the typed getters to see every property.
            pub fn base(&self) -> &AspectDataBase {
                &self.values.base
            }

            /// Mutably borrow the wrapped [`AspectDataBase`].
            pub fn base_mut(&mut self) -> &mut AspectDataBase {
                &mut self.values.base
            }

            /// Read a string-typed property, wrapping the result in an
            /// [`AspectPropertyValue`]. Absent or wrong-typed values become a
            /// no-value with an explanatory message.
            pub fn string_property(&self, name: &str) -> AspectPropertyValue<String> {
                HeldValues::converted(self.values.lookup(name, self.deferred()), |value| {
                    value.as_str().map(str::to_owned)
                })
            }

            /// Read a boolean-typed property, wrapping the result in an
            /// [`AspectPropertyValue`].
            pub fn bool_property(&self, name: &str) -> AspectPropertyValue<bool> {
                HeldValues::converted(self.values.lookup(name, self.deferred()), |value| {
                    value.as_bool()
                })
            }

            /// Read an integer-typed property, wrapping the result in an
            /// [`AspectPropertyValue`].
            pub fn integer_property(&self, name: &str) -> AspectPropertyValue<i64> {
                HeldValues::converted(self.values.lookup(name, self.deferred()), |value| {
                    value.as_integer()
                })
            }

            /// Read a double-typed property, wrapping the result in an
            /// [`AspectPropertyValue`]. Single-precision properties are
            /// surfaced as doubles too, so this serves every floating-point
            /// Device Detection property.
            pub fn double_property(&self, name: &str) -> AspectPropertyValue<f64> {
                HeldValues::converted(self.values.lookup(name, self.deferred()), |value| {
                    value.as_double()
                })
            }

            /// Read a string-list-typed property, wrapping the result in an
            /// [`AspectPropertyValue`]. A single string value is accepted and
            /// returned as a one-element list, since some sources return a
            /// scalar where the property is declared as a list.
            pub fn string_list_property(&self, name: &str) -> AspectPropertyValue<Vec<String>> {
                HeldValues::converted(self.values.lookup(name, self.deferred()), string_list)
            }

            /// Read a string-typed property through the slot of its typed
            /// accessor in [`TYPED_PROPERTY_NAMES`](crate::TYPED_PROPERTY_NAMES),
            /// as [`Self::string_property`] reads it by `name`. The generated
            /// [`DeviceData`](crate::DeviceData) accessors call this and its
            /// siblings.
            pub fn string_property_at(
                &self,
                slot: usize,
                name: &str,
            ) -> AspectPropertyValue<String> {
                HeldValues::converted(
                    self.values.lookup_at(slot, name, self.deferred()),
                    |value| value.as_str().map(str::to_owned),
                )
            }

            /// Read a boolean-typed property through its typed accessor's
            /// slot.
            pub fn bool_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<bool> {
                HeldValues::converted(
                    self.values.lookup_at(slot, name, self.deferred()),
                    |value| value.as_bool(),
                )
            }

            /// Read an integer-typed property through its typed accessor's
            /// slot.
            pub fn integer_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<i64> {
                HeldValues::converted(
                    self.values.lookup_at(slot, name, self.deferred()),
                    |value| value.as_integer(),
                )
            }

            /// Read a double-typed property through its typed accessor's
            /// slot.
            pub fn double_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<f64> {
                HeldValues::converted(
                    self.values.lookup_at(slot, name, self.deferred()),
                    |value| value.as_double(),
                )
            }

            /// Read a string-list-typed property through its typed
            /// accessor's slot.
            pub fn string_list_property_at(
                &self,
                slot: usize,
                name: &str,
            ) -> AspectPropertyValue<Vec<String>> {
                HeldValues::converted(
                    self.values.lookup_at(slot, name, self.deferred()),
                    string_list,
                )
            }
        }

        impl sealed::AccessorReads for $name {
            fn string_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<String> {
                $name::string_property_at(self, slot, name)
            }

            fn bool_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<bool> {
                $name::bool_property_at(self, slot, name)
            }

            fn integer_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<i64> {
                $name::integer_property_at(self, slot, name)
            }

            fn double_property_at(&self, slot: usize, name: &str) -> AspectPropertyValue<f64> {
                $name::double_property_at(self, slot, name)
            }

            fn string_list_property_at(
                &self,
                slot: usize,
                name: &str,
            ) -> AspectPropertyValue<Vec<String>> {
                $name::string_list_property_at(self, slot, name)
            }
        }

        impl AspectData for $name {
            fn engine_keys(&self) -> &[String] {
                self.values.base.engine_keys()
            }

            fn cache_hit(&self) -> bool {
                self.values.base.cache_hit()
            }
        }
    };
}

/// The device data an on-premise engine gives, which reads its values from
/// the native results when they are requested.
///
/// `DeviceDataBase` embeds an [`AspectDataBase`] for the property bag, engine
/// keys and cache-hit flag, and implements [`DeviceData`](crate::DeviceData)
/// by reading each typed property out of that bag. An engine builds one of
/// these and fills the bag through [`DeviceDataBase::set`] /
/// [`DeviceDataBase::insert`]. A caller reads it through [`DEVICE_DATA_KEY`],
/// which gives it as `&dyn DeviceData`, as it gives the [`DeviceDataCloud`] a
/// cloud engine builds, so the same code reads the result of either engine.
///
/// The bag keys are the property names (for example `IsMobile`,
/// `HardwareVendor`). Lookups are case-insensitive, so an engine that populates
/// `ismobile` and a caller that reads `IsMobile` agree.
///
/// An on-premise engine also attaches a [`DevicePropertyReader`] through
/// [`DeviceDataBase::with_reader`], and a property not in the bag is then read
/// from the native results the first time it is requested. A property the
/// results hold no value for carries the reason the reader gives. The reads
/// take no lock, so the type is not `Sync`, and a member of a parallel group
/// reads it, when it was added before the group, only through the `unsafe`
/// reads of [`FlowData`](fiftyone_pipeline_core::FlowData).
///
/// A property held through [`DeviceDataBase::insert_no_value`] has no value
/// and carries the message given with it.
///
/// A property the data does not hold in any of these ways is missing. When
/// the engine added a
/// [`MissingPropertySource`](fiftyone_pipeline_engines::MissingPropertySource)
/// to the wrapped [`AspectDataBase`], its no-value carries the reason, as
/// .NET's `PropertyMissingException` does, and each read of the property logs
/// a warning, as .NET's aspect data does.
///
/// # Example
///
/// ```
/// use fiftyone_device_detection_shared::{DeviceData, DeviceDataBase};
///
/// let device = DeviceDataBase::new()
///     .set("IsMobile", true)
///     .set("PlatformName", "Android");
///
/// assert_eq!(*device.is_mobile().value().unwrap(), true);
/// assert_eq!(device.platform_name().value().unwrap(), "Android");
///
/// // A property the engine did not populate is a no-value, not an error.
/// assert!(!device.browser_name().has_value());
///
/// // Anything reachable through the dynamic bag, including properties without
/// // a typed accessor, is still available by name.
/// use fiftyone_pipeline_core::ElementData;
/// assert_eq!(device.get("PlatformName").unwrap().as_str(), Some("Android"));
/// ```
#[derive(Debug, Clone)]
pub struct DeviceDataBase {
    values: HeldValues,
    /// The values read on request, when an engine attached a reader.
    deferred: Option<Box<DeferredValues>>,
}

impl DeviceDataBase {
    /// Create an empty device data attributed to the device-detection engine
    /// (data key [`DEVICE_ELEMENT_DATA_KEY`]).
    pub fn new() -> Self {
        DeviceDataBase::from_base(AspectDataBase::new(DEVICE_ELEMENT_DATA_KEY))
    }

    /// Create a device data wrapping an existing [`AspectDataBase`].
    ///
    /// Used by an engine that has built its property bag separately, for
    /// example when restoring a cached result, so the engine keys and cache-hit
    /// flag carried by the `AspectDataBase` are preserved.
    pub fn from_base(base: AspectDataBase) -> Self {
        DeviceDataBase {
            values: HeldValues::new(base, "DeviceDataBase"),
            deferred: None,
        }
    }

    /// Read every property not in the bag from `reader` when it is first
    /// requested, keeping each value once read.
    ///
    /// A value in the bag takes precedence over the reader's. Reads take no
    /// lock, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#results-instances)
    /// requires, so the data is not `Sync` and the compiler refuses code that
    /// shares it across threads. A caller that must share it wraps it in a
    /// lock of its own. A clone reads every property the reader holds, so it
    /// shares nothing with the data it was cloned from.
    pub fn with_reader(mut self, reader: impl DevicePropertyReader + 'static) -> Self {
        self.deferred = Some(Box::new(DeferredValues {
            reader: Box::new(reader),
            read: UnsafeCell::new(Vec::new()),
        }));
        self
    }

    /// The stored string of each property, where the reader the engine
    /// attached holds its values as strings and parses them, as the
    /// on-premise engine's does, or `None` where it does not. The typed
    /// accessors are unchanged either way.
    pub fn values_as_string(&self) -> Option<&dyn ProvidesValuesAsString> {
        self.deferred
            .as_ref()
            .filter(|deferred| deferred.reader.holds_values_as_strings())
            .map(|_| self as &dyn ProvidesValuesAsString)
    }

    /// The values the reader has read, when there is a reader.
    fn deferred(&self) -> Option<&DeferredValues> {
        self.deferred.as_deref()
    }
}

shared_device_data!(DeviceDataBase);

/// The device data a cloud engine gives, which holds every value the cloud
/// response gave and reads nothing on request.
///
/// It has the methods of [`DeviceDataBase`] that build and read the values,
/// and implements [`DeviceData`](crate::DeviceData) in the same way, but takes
/// no reader. So the type is `Sync`, and a member of a parallel group reads
/// it, when it was added before the group, with
/// [`FlowData::get`](fiftyone_pipeline_core::FlowData::get) and the other
/// reads that need no `unsafe`, as it reads any other data.
///
/// [`DEVICE_DATA_KEY`] reads it as `&dyn DeviceData`, as it reads a
/// [`DeviceDataBase`].
///
/// ```
/// use fiftyone_device_detection_shared::{DeviceData, DeviceDataCloud};
/// use fiftyone_pipeline_core::ElementData;
///
/// let device = DeviceDataCloud::new().set("IsMobile", true);
/// assert!(*device.is_mobile().value().unwrap());
/// assert!(device.as_sync().is_some());
/// ```
#[derive(Debug, Clone)]
pub struct DeviceDataCloud {
    values: HeldValues,
}

impl DeviceDataCloud {
    /// Create an empty device data attributed to the device-detection engine
    /// (data key [`DEVICE_ELEMENT_DATA_KEY`]).
    pub fn new() -> Self {
        DeviceDataCloud::from_base(AspectDataBase::new(DEVICE_ELEMENT_DATA_KEY))
    }

    /// Create a device data wrapping an existing [`AspectDataBase`], so the
    /// engine keys and cache-hit flag it carries are preserved.
    pub fn from_base(base: AspectDataBase) -> Self {
        DeviceDataCloud {
            values: HeldValues::new(base, "DeviceDataCloud"),
        }
    }

    /// Cloud data has no reader, so every read is of the values it holds.
    fn deferred(&self) -> Option<&DeferredValues> {
        None
    }
}

shared_device_data!(DeviceDataCloud);

/// The device data types of this crate that a `&dyn DeviceData` can be.
enum Shipped<'a> {
    OnPremise(&'a DeviceDataBase),
    Cloud(&'a DeviceDataCloud),
    Other,
}

/// The reads by name of [`DeviceDataBase`] and [`DeviceDataCloud`], for the
/// `&dyn DeviceData` that [`DEVICE_DATA_KEY`] gives, so a caller reads by
/// name whichever engine gave the data.
///
/// For data of another type that implements
/// [`DeviceData`](crate::DeviceData), each read gives no value, with a
/// reason saying the implementation does not provide it.
impl dyn DeviceData {
    /// The data as one of the types of this crate.
    fn shipped(&self) -> Shipped<'_> {
        let data = self.as_any();
        if let Some(cloud) = data.downcast_ref::<DeviceDataCloud>() {
            return Shipped::Cloud(cloud);
        }
        match data.downcast_ref::<DeviceDataBase>() {
            Some(on_premise) => Shipped::OnPremise(on_premise),
            None => Shipped::Other,
        }
    }

    /// As [`DeviceDataBase::string_property`].
    pub fn string_property(&self, name: &str) -> AspectPropertyValue<String> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.string_property(name),
            Shipped::Cloud(data) => data.string_property(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`DeviceDataBase::bool_property`].
    pub fn bool_property(&self, name: &str) -> AspectPropertyValue<bool> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.bool_property(name),
            Shipped::Cloud(data) => data.bool_property(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`DeviceDataBase::integer_property`].
    pub fn integer_property(&self, name: &str) -> AspectPropertyValue<i64> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.integer_property(name),
            Shipped::Cloud(data) => data.integer_property(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`DeviceDataBase::double_property`].
    pub fn double_property(&self, name: &str) -> AspectPropertyValue<f64> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.double_property(name),
            Shipped::Cloud(data) => data.double_property(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`DeviceDataBase::string_list_property`].
    pub fn string_list_property(&self, name: &str) -> AspectPropertyValue<Vec<String>> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.string_list_property(name),
            Shipped::Cloud(data) => data.string_list_property(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`DeviceDataBase::values_as_string`], which only the on-premise
    /// engine's data offers.
    pub fn values_as_string(&self) -> Option<&dyn ProvidesValuesAsString> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.values_as_string(),
            Shipped::Cloud(_) | Shipped::Other => None,
        }
    }
}

/// The no-value a read by name gives for device data of a type this crate
/// does not know.
fn not_provided<T>(name: &str) -> AspectPropertyValue<T> {
    AspectPropertyValue::no_value(format!(
        "Property '{name}' is not provided by this implementation of DeviceData."
    ))
}

/// A string list, or a single string as a one-element list.
fn string_list(value: PropertyValue) -> Option<Vec<String>> {
    match value {
        PropertyValue::StringList(list) => Some(list),
        PropertyValue::String(s) => Some(vec![s]),
        _ => None,
    }
}

impl Default for DeviceDataBase {
    fn default() -> Self {
        DeviceDataBase::new()
    }
}

impl From<DeviceDataCloud> for DeviceDataBase {
    /// Device data holding the same values and no reader, for a list that
    /// also holds data an on-premise engine gave, such as a
    /// [`MultiDeviceData`](crate::MultiDeviceData).
    fn from(cloud: DeviceDataCloud) -> Self {
        let mut values = cloud.values;
        values.type_name = "DeviceDataBase";
        DeviceDataBase {
            values,
            deferred: None,
        }
    }
}

impl Default for DeviceDataCloud {
    fn default() -> Self {
        DeviceDataCloud::new()
    }
}

impl ProvidesValuesAsString for DeviceDataBase {
    /// The string the reader stores for the property, read each time. A
    /// property in the bag, or one the reader does not hold as a string such
    /// as a match metric, is looked up as the typed accessors look it up,
    /// giving a string value as it is and no value for any other. A property
    /// with no value has the message the typed accessors give.
    fn value_as_string(&self, name: &str) -> AspectPropertyValue<String> {
        let in_bag = self.values.base.values().get_value(name).is_some()
            || self.values.no_value_message(name).is_some();
        let stored = if in_bag {
            None
        } else {
            self.deferred()
                .and_then(|deferred| deferred.stored_string(name))
        };
        let lookup = match stored {
            Some(outcome) => self
                .values
                .lookup_outcome(outcome.map(|value| value.map(PropertyValue::String)), name),
            None => self.values.lookup(name, self.deferred()),
        };
        HeldValues::converted(lookup, |value| value.as_str().map(str::to_owned))
    }
}

impl ElementData for DeviceDataBase {
    fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
        self.values.get(name, self.deferred())
    }

    /// Whether the bag, the properties held with no value or the reader hold
    /// the property. Unless the wrapped
    /// [`AspectDataBase`] knows its missing properties, through a
    /// [`MissingPropertySource`](fiftyone_pipeline_engines::MissingPropertySource)
    /// or a failed cloud request, it answers `true`, because without one the
    /// data cannot say which properties should be there.
    fn has_property(&self, name: &str) -> bool {
        self.values.has_property(name, self.deferred())
    }

    /// The names of the properties in the bag and those held with no value,
    /// in the order they were added, then those the reader holds, with or
    /// without a value, as .NET's data lists every property it holds. A
    /// property with no value is listed so the JSON builder writes it as
    /// null with the reason, in the place it was added. Listing reads
    /// nothing.
    fn keys(&self) -> Vec<String> {
        self.values.keys(self.deferred())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl ElementData for DeviceDataCloud {
    fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
        self.values.get(name, None)
    }

    /// Whether the bag or the properties held with no value hold the
    /// property, answered as [`DeviceDataBase`] answers it.
    fn has_property(&self, name: &str) -> bool {
        self.values.has_property(name, None)
    }

    /// The names of the properties in the bag and those held with no value,
    /// in the order they were added, as [`DeviceDataBase`] lists them, so
    /// the JSON builder writes a property with no value as null with the
    /// reason, in the place the cloud response gave it.
    fn keys(&self) -> Vec<String> {
        self.values.keys(None)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn as_sync(&self) -> Option<&(dyn ElementData + Sync)> {
        Some(self)
    }
}

// ---------------------------------------------------------------------------
// Property metadata
// ---------------------------------------------------------------------------

/// The declared core value type for a property, looked up in the generated
/// table case-insensitively.
///
/// Returns [`None`] when the property is not one of the generated set, so a
/// caller can decide its own default (the on-premise engine treats an unknown
/// data-file property as a plain string, the lossless default for the native
/// string reader).
pub fn declared_property_value_type(name: &str) -> Option<PropertyValueType> {
    GENERATED_PROPERTY_TYPES
        .iter()
        .find(|(generated, _)| generated.eq_ignore_ascii_case(name))
        .map(|(_, value_type)| *value_type)
}

/// Every property name the generated model surfaces, in name order.
pub fn generated_property_names() -> Vec<&'static str> {
    GENERATED_PROPERTY_TYPES
        .iter()
        .map(|(name, _)| *name)
        .collect()
}

/// Build the core [`PropertyMetaData`] for every generated property, owned by
/// the [`DEVICE_ELEMENT_DATA_KEY`] element. A wrapper with no richer metadata
/// source can publish this set directly.
pub fn default_property_metadata() -> Vec<PropertyMetaData> {
    GENERATED_PROPERTY_TYPES
        .iter()
        .map(|(name, value_type)| {
            PropertyMetaData::new(*name, DEVICE_ELEMENT_DATA_KEY, *value_type)
        })
        .collect()
}

/// Build the aspect [`AspectPropertyMetaData`] for every generated property.
pub fn default_aspect_property_metadata() -> Vec<AspectPropertyMetaData> {
    default_property_metadata()
        .into_iter()
        .map(AspectPropertyMetaData::from_core)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceData;
    use fiftyone_pipeline_engines::{
        EngineDeployment, MissingPropertyReason, MissingPropertySource,
    };
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn data_key_string_is_device() {
        assert_eq!(DEVICE_ELEMENT_DATA_KEY, "device");
        assert_eq!(DEVICE_DATA_KEY.name(), "device");
    }

    #[test]
    fn present_values_are_returned_typed() {
        let device = DeviceDataBase::new()
            .set("IsMobile", true)
            .set("HardwareVendor", "Apple")
            .set("DeviceType", "SmartPhone")
            .set("PlatformName", "iOS")
            .set("PlatformVersion", "17.0")
            .set("BrowserName", "Mobile Safari")
            .set("BrowserVersion", "17.0")
            .set("ScreenPixelsWidth", 1170i64)
            .set("ScreenPixelsHeight", 2532i64)
            .set("IsCrawler", false);

        assert!(*device.is_mobile().value().unwrap());
        assert_eq!(device.hardware_vendor().value().unwrap(), "Apple");
        assert_eq!(device.device_type().value().unwrap(), "SmartPhone");
        assert_eq!(device.platform_name().value().unwrap(), "iOS");
        assert_eq!(device.platform_version().value().unwrap(), "17.0");
        assert_eq!(device.browser_name().value().unwrap(), "Mobile Safari");
        assert_eq!(device.browser_version().value().unwrap(), "17.0");
        assert_eq!(*device.screen_pixels_width().value().unwrap(), 1170);
        assert_eq!(*device.screen_pixels_height().value().unwrap(), 2532);
        assert!(!*device.is_crawler().value().unwrap());
    }

    #[test]
    fn case_insensitive_property_names() {
        // An engine that writes lowercase keys is read by the canonical
        // accessor, because the bag folds case.
        let device = DeviceDataBase::new().set("ismobile", true);
        assert!(*device.is_mobile().value().unwrap());
    }

    #[test]
    fn absent_values_are_no_value_with_message() {
        let device = DeviceDataBase::new();
        let mobile = device.is_mobile();
        assert!(!mobile.has_value());
        assert_eq!(mobile.no_value_message(), Some(ABSENT_MESSAGE));

        let vendor = device.hardware_vendor();
        assert!(!vendor.has_value());
        assert_eq!(vendor.no_value_message(), Some(ABSENT_MESSAGE));
    }

    #[test]
    fn match_metrics_round_trip() {
        let device = DeviceDataBase::new()
            .set("DeviceId", "12345-67890-11111-22222")
            .set("MatchedNodes", 3i64)
            .set("Difference", 0i64)
            .set("Drift", 1i64)
            .set("Iterations", 42i64)
            .set("Method", "Exact");

        assert_eq!(
            device.device_id().value().unwrap(),
            "12345-67890-11111-22222"
        );
        assert_eq!(*device.matched_nodes().value().unwrap(), 3);
        assert_eq!(*device.difference().value().unwrap(), 0);
        assert_eq!(*device.drift().value().unwrap(), 1);
        assert_eq!(*device.iterations().value().unwrap(), 42);
        assert_eq!(device.method().value().unwrap(), "Exact");
    }

    #[test]
    fn list_property_accepts_list_and_scalar() {
        let from_list = DeviceDataBase::new().set(
            "HardwareName",
            vec!["iPhone".to_owned(), "iPhone 15".to_owned()],
        );
        assert_eq!(
            from_list.hardware_name().value().unwrap(),
            &["iPhone".to_owned(), "iPhone 15".to_owned()]
        );

        let from_scalar = DeviceDataBase::new().set("HardwareName", "iPhone");
        assert_eq!(
            from_scalar.hardware_name().value().unwrap(),
            &["iPhone".to_owned()]
        );
    }

    #[test]
    fn wrong_type_is_reported() {
        // IsMobile is stored as a string here, so the bool accessor cannot
        // honour it and reports the wrong-type message rather than a panic.
        let device = DeviceDataBase::new().set("IsMobile", "true");
        let mobile = device.is_mobile();
        assert!(!mobile.has_value());
        assert_eq!(mobile.no_value_message(), Some(WRONG_TYPE_MESSAGE));
    }

    #[test]
    fn aspect_and_element_data_are_inherited() {
        let mut device = DeviceDataBase::new().set("IsMobile", true);
        assert_eq!(device.engine_keys(), ["device"]);
        assert!(!device.cache_hit());
        device.set_cache_hit();
        assert!(device.cache_hit());

        // Reachable as the dynamic bag and through the aspect trait object.
        let as_element: &dyn ElementData = &device;
        assert_eq!(as_element.get("IsMobile").unwrap().as_bool(), Some(true));
        assert!(as_element.get("DeviceType").is_err());
    }

    #[test]
    fn dynamic_bag_reaches_untyped_properties() {
        // A property without a typed accessor is still readable by name,
        // demonstrating the documented fallback.
        let device = DeviceDataBase::new().set("ScreenMMWidth", 71.0f64);
        assert_eq!(device.get("ScreenMMWidth").unwrap().as_double(), Some(71.0));
        assert!(device.keys().iter().any(|k| k == "screenmmwidth"));
    }

    /// A reader over fixed outcomes that counts how often each is read.
    struct CountingReader {
        names: Vec<String>,
        outcomes: Vec<Result<Option<PropertyValue>, String>>,
        reads: Arc<Mutex<HashMap<String, usize>>>,
    }

    impl CountingReader {
        fn new() -> (Self, Arc<Mutex<HashMap<String, usize>>>) {
            let reads = Arc::new(Mutex::new(HashMap::new()));
            let reader = CountingReader {
                names: ["ismobile", "platformname", "browsername", "hardwarevendor"]
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
                outcomes: vec![
                    Ok(Some(PropertyValue::Bool(true))),
                    Ok(Some(PropertyValue::from("Android"))),
                    Ok(None),
                    Err("the native read failed".to_owned()),
                ],
                reads: Arc::clone(&reads),
            };
            (reader, reads)
        }
    }

    impl DevicePropertyReader for CountingReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.names.iter().position(|known| known == name)
        }

        fn read_property(&self, position: usize) -> Result<Option<PropertyValue>, String> {
            *self
                .reads
                .lock()
                .unwrap()
                .entry(self.names[position].clone())
                .or_insert(0) += 1;
            self.outcomes[position].clone()
        }
    }

    fn reads_of(reads: &Mutex<HashMap<String, usize>>, name: &str) -> usize {
        reads.lock().unwrap().get(name).copied().unwrap_or(0)
    }

    #[test]
    fn reader_reads_only_the_properties_requested() {
        let (reader, reads) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(reader);
        assert!(*device.is_mobile().value().unwrap());
        assert_eq!(reads_of(&reads, "ismobile"), 1);
        assert_eq!(reads_of(&reads, "platformname"), 0);
        assert_eq!(reads_of(&reads, "hardwarevendor"), 0);
    }

    #[test]
    fn reader_reads_each_property_once() {
        let (reader, reads) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(reader);
        assert!(*device.is_mobile().value().unwrap());
        assert_eq!(device.get("ISMOBILE").unwrap().as_bool(), Some(true));
        assert!(*device.is_mobile().value().unwrap());
        assert_eq!(reads_of(&reads, "ismobile"), 1);
    }

    #[test]
    fn keys_list_every_property_with_or_without_a_value() {
        let (reader, reads) = CountingReader::new();
        let device = DeviceDataBase::new()
            .set("DeviceId", "1-2-3-4")
            .with_reader(reader);
        // The bag first, then the reader's names in its order, including
        // browsername, which has no value, and hardwarevendor, whose read
        // fails.
        assert_eq!(
            device.keys(),
            [
                "deviceid",
                "ismobile",
                "platformname",
                "browsername",
                "hardwarevendor"
            ]
        );
        // Listing the names reads nothing.
        for name in ["ismobile", "platformname", "browsername", "hardwarevendor"] {
            assert_eq!(reads_of(&reads, name), 0, "{name}");
        }
        // Each listed property without a value gives its reason.
        assert_eq!(
            device.get("browsername").unwrap_err().message,
            "No value for property 'browsername'."
        );
        assert_eq!(
            device.get("hardwarevendor").unwrap_err().message,
            "the native read failed"
        );
    }

    #[test]
    fn a_value_in_the_bag_wins_over_the_reader() {
        let (reader, reads) = CountingReader::new();
        let mut device = DeviceDataBase::new().with_reader(reader);
        device.insert("IsMobile", false);
        assert!(!*device.is_mobile().value().unwrap());
        assert_eq!(reads_of(&reads, "ismobile"), 0);
    }

    #[test]
    fn a_property_without_a_value_reads_as_absent() {
        let (reader, _) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(reader);
        let browser = device.browser_name();
        assert!(!browser.has_value());
        assert_eq!(browser.no_value_message(), Some(ABSENT_MESSAGE));
        assert!(device.get("BrowserName").is_err());
        assert!(device.get("NotAProperty").is_err());
    }

    #[test]
    fn a_failed_read_is_a_no_value_carrying_its_message() {
        let (reader, _) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(reader);
        let vendor = device.hardware_vendor();
        assert_eq!(vendor.no_value_message(), Some("the native read failed"));
        assert_eq!(
            device.get("HardwareVendor").unwrap_err().message,
            "the native read failed"
        );
    }

    /// A reader over the counting reader's outcomes that gives a reason for
    /// each property with no value.
    struct ReasonReader(CountingReader);

    impl DevicePropertyReader for ReasonReader {
        fn property_names(&self) -> &[String] {
            self.0.property_names()
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.0.position(name)
        }

        fn read_property(&self, position: usize) -> Result<Option<PropertyValue>, String> {
            self.0.read_property(position)
        }

        fn read_property_with_reason(
            &self,
            position: usize,
        ) -> Result<Result<PropertyValue, Option<String>>, String> {
            let reason = format!("no {}", self.0.names[position]);
            self.0
                .read_property(position)
                .map(|value| value.ok_or(Some(reason)))
        }
    }

    /// A property the reader holds with no value carries the reason the
    /// reader gives, by name and through its typed accessor, and is read
    /// once. A failed read keeps its own message.
    #[test]
    fn a_property_with_no_value_carries_the_readers_reason() {
        let (reader, reads) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(ReasonReader(reader));
        assert_eq!(
            device.browser_name().no_value_message(),
            Some("no browsername")
        );
        assert_eq!(
            device.get("BrowserName").unwrap_err().message,
            "no browsername"
        );
        assert_eq!(reads_of(&reads, "browsername"), 1);
        assert_eq!(
            device.hardware_vendor().no_value_message(),
            Some("the native read failed")
        );
        assert!(*device.is_mobile().value().unwrap());
    }

    /// The details of an engine whose metadata lists the reader's properties.
    fn missing_property_source() -> Arc<MissingPropertySource> {
        let properties = ["IsMobile", "PlatformName", "BrowserName", "HardwareVendor"]
            .iter()
            .map(|name| {
                AspectPropertyMetaData::new(
                    *name,
                    DEVICE_ELEMENT_DATA_KEY,
                    PropertyValueType::String,
                )
                .with_data_tiers(["Lite"])
            })
            .collect();
        Arc::new(
            MissingPropertySource::new(
                DEVICE_ELEMENT_DATA_KEY,
                "TestEngine",
                EngineDeployment::OnPremise,
                "Lite",
                properties,
            )
            .with_typed_properties(|name: &str| declared_property_value_type(name).is_some()),
        )
    }

    #[test]
    fn a_property_the_reader_cannot_read_gives_the_missing_reason() {
        let (reader, _) = CountingReader::new();
        let source = missing_property_source();
        let mut device = DeviceDataBase::new().with_reader(reader);
        device
            .base_mut()
            .add_missing_property_source(Arc::clone(&source));

        // DeviceType has an accessor, and the metadata does not list it.
        let device_type = source.reason("DeviceType");
        assert_eq!(
            device_type.reason,
            MissingPropertyReason::DataFileUpgradeRequired
        );
        assert_eq!(
            device.device_type().no_value_message(),
            Some(device_type.description.as_str())
        );
        assert_eq!(
            device.get("DeviceType").unwrap_err().message,
            device_type.description
        );

        let unknown = source.reason("NotAProperty");
        assert_eq!(unknown.reason, MissingPropertyReason::Unknown);
        assert_eq!(
            device.get("NotAProperty").unwrap_err().message,
            unknown.description
        );
        assert_eq!(
            device.string_property("NotAProperty").no_value_message(),
            Some(unknown.description.as_str())
        );
    }

    #[test]
    fn a_property_the_reader_reads_without_a_value_is_not_missing() {
        let (reader, _) = CountingReader::new();
        let mut device = DeviceDataBase::new().with_reader(reader);
        device
            .base_mut()
            .add_missing_property_source(missing_property_source());
        assert_eq!(
            device.browser_name().no_value_message(),
            Some(ABSENT_MESSAGE)
        );
        assert_eq!(
            device.get("BrowserName").unwrap_err().message,
            "No value for property 'BrowserName'."
        );
        assert!(*device.is_mobile().value().unwrap());
        assert_eq!(
            device.hardware_vendor().no_value_message(),
            Some("the native read failed")
        );
    }

    #[test]
    fn without_a_source_a_missing_property_keeps_the_bag_explanation() {
        let (reader, _) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(reader);
        assert_eq!(
            device.device_type().no_value_message(),
            Some(ABSENT_MESSAGE)
        );
        assert_eq!(
            device.get("DeviceType").unwrap_err().message,
            "No value for property 'DeviceType'."
        );
    }

    #[test]
    fn a_source_explains_a_property_missing_from_data_with_no_reader() {
        let mut device = DeviceDataBase::new().set("IsMobile", true);
        let source = missing_property_source();
        device
            .base_mut()
            .add_missing_property_source(Arc::clone(&source));
        assert_eq!(
            device.device_type().no_value_message(),
            Some(source.reason("DeviceType").description.as_str())
        );
        assert!(*device.is_mobile().value().unwrap());
    }

    #[test]
    fn a_source_lets_the_data_say_what_it_holds() {
        let (reader, reads) = CountingReader::new();
        let mut device = DeviceDataBase::new()
            .set("DeviceId", "1-2-3-4")
            .with_reader(reader);
        assert!(device.has_property("DeviceType"));

        device
            .base_mut()
            .add_missing_property_source(missing_property_source());
        // In the bag, then read with a value, with none, and failing.
        for name in ["DeviceId", "IsMobile", "browsername", "HardwareVendor"] {
            assert!(device.has_property(name), "{name}");
        }
        assert!(!device.has_property("DeviceType"));
        assert!(!device.has_property("NotAProperty"));
        // Asking reads nothing.
        assert_eq!(reads_of(&reads, "ismobile"), 0);
    }

    /// A message a cloud response gives for a property it returns as null.
    const NO_MATCH: &str = "No matching profiles were found.";

    #[test]
    fn a_property_held_with_no_value_gives_its_message() {
        let mut device = DeviceDataBase::new().set("IsMobile", true);
        device.insert_no_value("HardwareVendor", NO_MATCH);
        let vendor = device.hardware_vendor();
        assert!(!vendor.has_value());
        assert_eq!(vendor.no_value_message(), Some(NO_MATCH));
        assert_eq!(device.get("hardwarevendor").unwrap_err().message, NO_MATCH);
        assert!(device.has_property("HARDWAREVENDOR"));
        assert_eq!(device.keys(), ["ismobile", "hardwarevendor"]);
        assert!(device.base().values().get_value("hardwarevendor").is_none());
    }

    #[test]
    fn a_property_held_with_no_value_is_not_missing() {
        let mut device = DeviceDataBase::new();
        device.insert_no_value("HardwareVendor", NO_MATCH);
        device
            .base_mut()
            .add_missing_property_source(missing_property_source());
        assert!(device.has_property("HardwareVendor"));
        // The source would give "The reason for this is unknown...".
        assert_eq!(device.hardware_vendor().no_value_message(), Some(NO_MATCH));
        assert_eq!(device.get("HardwareVendor").unwrap_err().message, NO_MATCH);
        assert!(!device.has_property("DeviceType"));
    }

    #[test]
    fn keys_keep_the_order_properties_were_added_in() {
        let mut device = DeviceDataBase::new();
        device.insert_no_value("HardwareVendor", NO_MATCH);
        device.insert("IsMobile", true);
        device.insert("BrowserName", "Chrome");
        device.insert_no_value("PlatformName", NO_MATCH);
        device.insert("DeviceType", "Mobile");
        // A name given again keeps its first place.
        device.insert_no_value("hardwarevendor", NO_MATCH);
        device.insert("ismobile", false);
        assert_eq!(
            device.keys(),
            [
                "hardwarevendor",
                "ismobile",
                "browsername",
                "platformname",
                "devicetype"
            ]
        );
    }

    #[test]
    fn a_value_for_the_same_name_wins_over_no_value() {
        let mut device = DeviceDataBase::new();
        device.insert_no_value("HardwareVendor", NO_MATCH);
        device.insert("hardwarevendor", "Apple");
        assert_eq!(device.hardware_vendor().value().unwrap(), "Apple");
        assert_eq!(device.keys(), ["hardwarevendor"]);
    }

    #[test]
    fn no_value_wins_over_the_reader_and_is_listed_once() {
        let (reader, reads) = CountingReader::new();
        let mut device = DeviceDataBase::new()
            .set("DeviceId", "1-2-3-4")
            .with_reader(reader);
        device.insert_no_value("PlatformName", NO_MATCH);
        assert_eq!(device.platform_name().no_value_message(), Some(NO_MATCH));
        assert_eq!(reads_of(&reads, "platformname"), 0);
        assert_eq!(
            device.keys(),
            [
                "deviceid",
                "platformname",
                "ismobile",
                "browsername",
                "hardwarevendor"
            ]
        );
    }

    /// Reads from several threads, each holding a lock of the caller's own
    /// because the data takes none, agree and read once.
    // WebAssembly has no threads to spawn.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn reads_from_several_threads_agree_and_read_once() {
        let (reader, reads) = CountingReader::new();
        let device = Arc::new(Mutex::new(DeviceDataBase::new().with_reader(reader)));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let device = Arc::clone(&device);
                std::thread::spawn(move || {
                    let device = device.lock().unwrap();
                    device.platform_name().value().unwrap().clone()
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), "Android");
        }
        assert_eq!(reads_of(&reads, "platformname"), 1);
    }

    /// A reader that resolves each typed accessor's position once, as an
    /// engine's reader does when its data set loads, and counts the names
    /// looked up after that.
    struct SlotReader {
        inner: CountingReader,
        typed: Vec<Option<usize>>,
        lookups: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl SlotReader {
        fn new() -> (Self, Arc<std::sync::atomic::AtomicUsize>) {
            let (inner, _) = CountingReader::new();
            let typed = crate::TYPED_PROPERTY_NAMES
                .iter()
                .map(|name| inner.position(&name.to_lowercase()))
                .collect();
            let lookups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let reader = SlotReader {
                inner,
                typed,
                lookups: Arc::clone(&lookups),
            };
            (reader, lookups)
        }
    }

    impl DevicePropertyReader for SlotReader {
        fn property_names(&self) -> &[String] {
            self.inner.property_names()
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.lookups
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.position(name)
        }

        fn read_property(&self, position: usize) -> Result<Option<PropertyValue>, String> {
            self.inner.read_property(position)
        }

        fn typed_positions(&self) -> Option<&[Option<usize>]> {
            Some(&self.typed)
        }
    }

    /// A typed read gives the value a read by name gives, from the position
    /// the read by name finds, and looks no name up.
    #[test]
    fn a_typed_read_and_a_read_by_name_give_the_same_value_and_index() {
        let (reader, lookups) = SlotReader::new();
        let slot = crate::TYPED_PROPERTY_NAMES
            .iter()
            .position(|name| *name == "IsMobile")
            .expect("IsMobile has a typed accessor");
        assert_eq!(reader.typed[slot], reader.inner.position("ismobile"));
        assert_eq!(reader.typed[slot], Some(0));
        let device = DeviceDataBase::new().with_reader(reader);

        let typed = device.is_mobile();
        let no_value = device.browser_name();
        let failed = device.hardware_vendor();
        assert_eq!(
            lookups.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a typed read looked a name up"
        );
        assert_eq!(
            format!("{typed:?}"),
            format!("{:?}", device.bool_property("IsMobile"))
        );
        assert!(*typed.value().unwrap());
        assert_eq!(
            format!("{no_value:?}"),
            format!("{:?}", device.string_property("BrowserName"))
        );
        assert_eq!(
            format!("{failed:?}"),
            format!("{:?}", device.string_property("HardwareVendor"))
        );
    }

    /// A value in the bag takes precedence over the reader's for a typed read
    /// as it does for a read by name.
    #[test]
    fn a_typed_read_takes_a_value_in_the_bag_first() {
        let (reader, _) = SlotReader::new();
        let device = DeviceDataBase::new()
            .with_reader(reader)
            .set("IsMobile", false);
        assert!(!*device.is_mobile().value().unwrap());
    }

    /// Each generated accessor passes the slot of the property it reads in
    /// `TYPED_PROPERTY_NAMES`, and every slot is passed by one accessor.
    #[test]
    fn each_typed_accessor_passes_the_slot_of_its_property() {
        let source = include_str!("device_data.rs");
        let mut seen = vec![false; crate::TYPED_PROPERTY_NAMES.len()];
        for call in source.split("_property_at(").skip(1) {
            let (slot, rest) = call.split_once(", \"").expect("a slot and a name");
            let name = rest.split('"').next().expect("a name");
            let slot: usize = slot.parse().expect("a slot");
            assert_eq!(crate::TYPED_PROPERTY_NAMES[slot], name, "slot {slot}");
            assert!(!seen[slot], "slot {slot} is passed twice");
            seen[slot] = true;
        }
        assert!(seen.iter().all(|seen| *seen), "a slot no accessor passes");
    }

    /// A reader that counts its reads in a `Cell`, so it is `Send` but not
    /// `Sync`, as a reader over a results instance is.
    struct CellReader {
        names: Vec<String>,
        reads: std::cell::Cell<usize>,
    }

    impl DevicePropertyReader for CellReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.names.iter().position(|known| known == name)
        }

        fn read_property(&self, _position: usize) -> Result<Option<PropertyValue>, String> {
            self.reads.set(self.reads.get() + 1);
            Ok(Some(PropertyValue::String("Android".to_owned())))
        }
    }

    /// A reader need not be `Sync`, because one that reads a results instance
    /// is not safe to use from several threads at once.
    #[test]
    fn a_reader_that_is_not_sync_backs_device_data() {
        let device = DeviceDataBase::new().with_reader(CellReader {
            names: vec!["platformname".to_owned()],
            reads: std::cell::Cell::new(0),
        });
        assert_eq!(device.platform_name().value().unwrap().as_str(), "Android");
    }

    /// Implemented for every type, and a second time for every `Sync` type,
    /// so naming the item through it is ambiguous, and fails to compile,
    /// exactly when the type is `Sync`.
    trait AmbiguousIfSync<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    struct IsSync;
    impl<T: ?Sized + Sync> AmbiguousIfSync<IsSync> for T {}

    fn assert_send<T: Send>() {}
    /// Device data that reads a results instance is not safe to use from
    /// several threads at once, so it is `Send` but not `Sync`, and the
    /// compiler refuses code that shares one across threads.
    #[test]
    fn it_is_send_but_not_sync() {
        assert_send::<DeviceDataBase>();
        <DeviceDataBase as AmbiguousIfSync<_>>::check();
    }

    /// A clone reads every property the reader holds, once, and answers from
    /// those outcomes, so it never reads through the reader again.
    #[test]
    fn a_clone_reads_every_property_once_and_keeps_the_outcomes() {
        let (reader, reads) = CountingReader::new();
        let device = DeviceDataBase::new().with_reader(reader);
        assert!(*device.is_mobile().value().unwrap());
        let copy = device.clone();
        let names = ["ismobile", "platformname", "browsername", "hardwarevendor"];
        for name in names {
            assert_eq!(reads_of(&reads, name), 1, "{name}");
        }
        let platform = device.get("PlatformName").unwrap();
        drop(device);
        assert!(*copy.is_mobile().value().unwrap());
        assert_eq!(copy.get("platformname").unwrap(), platform);
        assert_eq!(
            copy.get("browsername").unwrap_err().message,
            "No value for property 'browsername'."
        );
        assert_eq!(
            copy.get("hardwarevendor").unwrap_err().message,
            "the native read failed"
        );
        for name in names {
            assert_eq!(reads_of(&reads, name), 1, "{name}");
        }
    }

    fn assert_sync<T: Sync>() {}

    /// Cloud device data holds its values and reads nothing on request, so
    /// it is `Sync` and says so, where device data that can read a results
    /// instance does not.
    #[test]
    fn cloud_data_is_sync_and_says_so() {
        assert_sync::<DeviceDataCloud>();
        assert_send::<DeviceDataCloud>();
        assert!(DeviceDataCloud::new().as_sync().is_some());
        assert!(DeviceDataBase::new().as_sync().is_none());
    }

    /// Cloud data built the way the cloud engine builds it reads as data
    /// with no reader built the same way does, and a conversion keeps every
    /// value.
    #[test]
    fn cloud_data_reads_as_data_with_no_reader_does() {
        let mut cloud = DeviceDataCloud::new()
            .set("IsMobile", true)
            .set("HardwareName", "Pixel");
        let mut base = DeviceDataBase::new()
            .set("IsMobile", true)
            .set("HardwareName", "Pixel");
        cloud.insert_no_value("HardwareVendor", "Not in the response.");
        base.insert_no_value("HardwareVendor", "Not in the response.");

        assert_eq!(cloud.keys(), base.keys());
        for name in ["IsMobile", "HardwareName", "HardwareVendor", "Absent"] {
            assert_eq!(
                format!("{:?}", cloud.get(name)),
                format!("{:?}", base.get(name)),
                "{name}"
            );
        }
        assert_eq!(
            format!("{:?}", cloud.hardware_name()),
            format!("{:?}", base.hardware_name())
        );
        assert_eq!(
            cloud.hardware_vendor().no_value_message(),
            Some("Not in the response.")
        );

        let converted = DeviceDataBase::from(cloud.clone());
        assert_eq!(converted.keys(), cloud.keys());
        assert_eq!(
            format!("{:?}", converted.is_mobile()),
            format!("{:?}", cloud.is_mobile())
        );
    }

    /// The shared key reads device data of either type as the trait both
    /// implement, and nothing of another type.
    #[test]
    fn the_shared_key_reads_either_type() {
        let base = DeviceDataBase::new().set("PlatformName", "iOS");
        let cloud = DeviceDataCloud::new().set("PlatformName", "Android");
        let read = |data: &dyn ElementData| {
            DEVICE_DATA_KEY
                .read(data)
                .map(|device| device.platform_name().value().unwrap().clone())
        };
        assert_eq!(read(&base).as_deref(), Some("iOS"));
        assert_eq!(read(&cloud).as_deref(), Some("Android"));
        assert!(read(&MapElementData::new().set("PlatformName", "iOS")).is_none());
    }

    /// The reads by name of either type are reached through the trait object
    /// the shared key gives, and data of another type gives no value.
    #[test]
    fn reads_by_name_through_the_trait_object() {
        let (reader, _reads) = CountingReader::new();
        let base = DeviceDataBase::new().with_reader(reader);
        let cloud = DeviceDataCloud::new()
            .set("IsMobile", false)
            .set("PlatformName", "Android");
        let base: &dyn DeviceData = &base;
        let cloud: &dyn DeviceData = &cloud;
        assert_eq!(base.bool_property("IsMobile").value().ok(), Some(&true));
        assert_eq!(cloud.bool_property("IsMobile").value().ok(), Some(&false));
        assert_eq!(
            cloud
                .string_property("PlatformName")
                .value()
                .ok()
                .map(String::as_str),
            Some("Android")
        );
        assert_eq!(
            format!("{:?}", cloud.string_list_property("PlatformName")),
            format!(
                "{:?}",
                DeviceDataCloud::new()
                    .set("PlatformName", "Android")
                    .string_list_property("PlatformName")
            )
        );
        assert!(base.values_as_string().is_none());
        assert!(cloud.values_as_string().is_none());

        struct Other(AspectDataBase);
        impl ElementData for Other {
            fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
                self.0.get(name)
            }
            fn keys(&self) -> Vec<String> {
                self.0.keys()
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
        }
        impl AspectData for Other {
            fn engine_keys(&self) -> &[String] {
                self.0.engine_keys()
            }
            fn cache_hit(&self) -> bool {
                false
            }
        }
        impl sealed::AccessorReads for Other {
            fn string_property_at(&self, _: usize, name: &str) -> AspectPropertyValue<String> {
                not_provided(name)
            }
            fn bool_property_at(&self, _: usize, name: &str) -> AspectPropertyValue<bool> {
                not_provided(name)
            }
            fn integer_property_at(&self, _: usize, name: &str) -> AspectPropertyValue<i64> {
                not_provided(name)
            }
            fn double_property_at(&self, _: usize, name: &str) -> AspectPropertyValue<f64> {
                not_provided(name)
            }
            fn string_list_property_at(
                &self,
                _: usize,
                name: &str,
            ) -> AspectPropertyValue<Vec<String>> {
                not_provided(name)
            }
        }
        let other = Other(AspectDataBase::new(DEVICE_ELEMENT_DATA_KEY).set("IsMobile", true));
        let other: &dyn DeviceData = &other;
        assert_eq!(
            other.bool_property("IsMobile").no_value_message(),
            Some("Property 'IsMobile' is not provided by this implementation of DeviceData.")
        );
    }
}
