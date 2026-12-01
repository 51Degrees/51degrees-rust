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

//! The IP-intelligence element-data backing the engines populate.
//!
//! This is the IP Intelligence counterpart of the device-detection
//! `device-detection-shared::data` module. It defines the concrete backing
//! the on-premise engine populates ([`IpIntelligenceDataBase`]) and the one
//! the cloud engine populates ([`IpIntelligenceDataCloud`]), the
//! [`TypedKey`] ([`IP_DATA_KEY`]) that reads either, and the value stores and
//! metadata helpers around them. The strongly-typed read trait
//! ([`IpIntelligenceData`](crate::IpIntelligenceData)) and its accessor set live
//! in the generated [`crate::ip_intelligence_data`] module; this module supplies
//! the by-name typed stores those accessors delegate to. The crate root
//! re-exports every public item.
//!
//! # Plain and weighted properties
//!
//! Most IP Intelligence properties are *plain*: a single IP resolves to one
//! definite value of the property's declared type, for example the country name
//! ([`String`]), an `IsVPN` flag ([`bool`]), the latitude ([`f32`]) or the UTC
//! offset ([`i32`]). The generated accessors return those directly, wrapped in
//! an [`AspectPropertyValue`] so an absent value carries the engine's no-value
//! reason. The area is held as a [`WktString`], which
//! [`IpIntelligenceDataBase::wkt_string`] reads, and the generated `areas`
//! accessor gives its text as a [`String`].
//!
//! A small number of properties are *weighted*: the engine returns several
//! candidate values for them, each with a `0.0..=1.0` confidence weighting. In
//! the data file these are the `weightedstring` properties
//! (`CountryCodesGeographical`, `CountryCodesPopulation`, `Mcc` and
//! `StateGeoNameIdsGeographical`). Their
//! accessors return an ordered `Vec<`[`WeightedValue`]`<String>>`, and they also
//! appear in the dynamic [`ElementData::get`] bag as a
//! [`PropertyValue::KeyValueList`] of records, each holding the raw weighting
//! (0 to 65,535) under `rawweighting` and the candidate under `value`, which is
//! how the JSON builder writes them and the cloud service sends them.
//! Every other property is also read as a weighted value through
//! [`IpIntelligenceDataBase::weighted_string`], being its value as text with
//! the full weighting, as the IP Intelligence data model requires.
//!
//! Both engines populate their backing the same way: a plain value is stored
//! through one of the `set_*` builders (for example
//! [`IpIntelligenceDataBase::set_string`]); a weighted property is stored
//! through [`IpIntelligenceDataBase::set_weighted_string`], which sorts the
//! candidates high weighting first and writes the flattened dynamic-bag mirror.

use std::any::Any;
use std::borrow::Cow;
use std::cell::UnsafeCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

use fiftyone_pipeline_core::{
    ElementData, NoValueError, PropertyMetaData, PropertyValue, PropertyValueType, TypedKey,
    WeightedValue, WktString,
};
use fiftyone_pipeline_engines::{
    AspectData, AspectDataBase, AspectPropertyMetaData, AspectPropertyValue,
};

use crate::ip_intelligence_data::GENERATED_PROPERTY_TYPES;
use crate::IpIntelligenceData;

/// The string element-data key under which IP-intelligence data is stored in a
/// flow data.
///
/// Both the cloud and on-premise engines store the data under the key `"ip"`.
pub const IP_DATA_KEY_NAME: &str = "ip";

/// The typed handle used to read IP Intelligence data from a
/// [`fiftyone_pipeline_core::FlowData`], whichever engine gave it.
///
/// Both the cloud and on-premise engines write their result under the data
/// key [`IP_DATA_KEY_NAME`], the on-premise engine as an
/// [`IpIntelligenceDataBase`] and the cloud engine as an
/// [`IpIntelligenceDataCloud`]. An application calls
/// `flow_data.get(IP_DATA_KEY)` and reads the result as
/// `&dyn IpIntelligenceData`, the trait both implement, without caring which
/// engine produced it, as the specification reads it with
/// `flowData.Get<IIPIntelligenceData>()`.
///
/// The reads by name of both types, such as
/// [`IpIntelligenceDataBase::weighted_string`], are on
/// `dyn IpIntelligenceData` too. To read the concrete type, use the engine's
/// own key, such as `IpIntelligenceOnPremiseEngine::DATA_KEY`, or downcast it
/// through [`ElementData::as_any`]. An engine creates its data exactly once
/// with [`FlowData::get_or_add`](fiftyone_pipeline_core::FlowData::get_or_add)
/// and a key for its own type, such as
/// `TypedKey::<IpIntelligenceDataBase>::new(IP_DATA_KEY_NAME)`.
pub const IP_DATA_KEY: TypedKey<dyn IpIntelligenceData> =
    TypedKey::with_read(IP_DATA_KEY_NAME, ip_intelligence_data);

/// `data` as IP Intelligence data, when it is an [`IpIntelligenceDataCloud`]
/// or an [`IpIntelligenceDataBase`].
fn ip_intelligence_data(data: &dyn ElementData) -> Option<&dyn IpIntelligenceData> {
    let data = data.as_any();
    match data.downcast_ref::<IpIntelligenceDataCloud>() {
        Some(cloud) => Some(cloud),
        None => data
            .downcast_ref::<IpIntelligenceDataBase>()
            .map(|on_premise| on_premise as &dyn IpIntelligenceData),
    }
}

/// The key under which each flattened weighted record stores its candidate
/// value in the dynamic property bag mirror.
pub const WEIGHTED_RECORD_VALUE_KEY: &str = "value";

/// The key under which each flattened weighted record stores its raw
/// weighting in the dynamic property bag mirror, as a
/// [`PropertyValue::Integer`] from 0 to 65,535. Divide it by 65,535 for the
/// weighting from 0 to 1 that [`WeightedValue::weighting`] gives.
pub const WEIGHTED_RECORD_RAW_WEIGHTING_KEY: &str = "rawweighting";

// ---------------------------------------------------------------------------
// Value stores
// ---------------------------------------------------------------------------

/// A single plain value for one property, or a no-value with the reason.
///
/// This is the unit kept in [`IpIntelligenceDataBase`]'s plain typed stores. It
/// mirrors the two states of an [`AspectPropertyValue`]: a present value, or a
/// no-value message explaining why the engine determined nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum ValueStore<T> {
    /// A present value.
    Value(T),
    /// No value could be determined. The message explains why.
    NoValue {
        /// The explanation surfaced through the accessor when read.
        message: String,
    },
}

/// A weighted value store for a single weighted property.
///
/// Held only for the weighted properties (`CountryCodesGeographical`,
/// `CountryCodesPopulation`, `Mcc` and `StateGeoNameIdsGeographical`). It
/// mirrors the two states of an
/// [`AspectPropertyValue`]: an ordered list of weighted candidates, or a
/// no-value message. The list is held high weighting first; the constructor
/// sorts it for you.
#[derive(Debug, Clone, PartialEq)]
pub enum WeightedStore<T> {
    /// One or more weighted candidate values, ordered high weighting first.
    Values(Vec<WeightedValue<T>>),
    /// No value could be determined. The message explains why.
    NoValue {
        /// The explanation surfaced through the accessor when read.
        message: String,
    },
}

impl<T> WeightedStore<T> {
    /// Build a store from a list of weighted candidates, sorting it high
    /// weighting first.
    ///
    /// An empty list is stored as the [`WeightedStore::Values`] variant (an
    /// empty distribution), not as a no-value. Use [`WeightedStore::no_value`]
    /// when the engine could determine nothing.
    pub fn values(mut list: Vec<WeightedValue<T>>) -> Self {
        // Sort descending by raw weighting so the most probable candidate is
        // first. A stable sort keeps the engine's original order for ties.
        list.sort_by_key(|item| std::cmp::Reverse(item.raw_weighting));
        WeightedStore::Values(list)
    }

    /// Build a no-value store carrying the supplied explanatory message.
    pub fn no_value(message: impl Into<String>) -> Self {
        WeightedStore::NoValue {
            message: message.into(),
        }
    }

    /// Borrow the weighted list, or `Err(NoValueError)` carrying the stored
    /// message if this is a no-value.
    pub fn list(&self) -> Result<&[WeightedValue<T>], NoValueError> {
        match self {
            WeightedStore::Values(list) => Ok(list),
            WeightedStore::NoValue { message } => Err(NoValueError::new(message.clone())),
        }
    }
}

/// Build the flattened key-value mirror of a weighted list for the dynamic
/// property bag.
///
/// Each weighted candidate becomes a small ordered record with a
/// `rawweighting` entry (the raw weighting as an integer) and a `value` entry
/// (`to_value(&candidate)`), as .NET's property bag and JSON give it.
/// The result is wrapped as a [`PropertyValue::KeyValueList`] so it can be
/// stored in the embedded [`AspectDataBase`] and read through
/// [`ElementData::get`].
fn weighted_mirror<T, F>(list: &[WeightedValue<T>], to_value: F) -> PropertyValue
where
    F: Fn(&T) -> PropertyValue,
{
    let records = list
        .iter()
        .map(|weighted| {
            let mut record = BTreeMap::new();
            record.insert(
                WEIGHTED_RECORD_VALUE_KEY.to_owned(),
                to_value(&weighted.value),
            );
            record.insert(
                WEIGHTED_RECORD_RAW_WEIGHTING_KEY.to_owned(),
                PropertyValue::Integer(i64::from(weighted.raw_weighting)),
            );
            record
        })
        .collect();
    PropertyValue::KeyValueList(records)
}

// ---------------------------------------------------------------------------
// Values read on request
// ---------------------------------------------------------------------------

/// Reads the properties of one lookup from its native results when they are
/// requested.
///
/// An on-premise engine gives its [`IpIntelligenceDataBase`] a reader rather
/// than a copy of every value, so a caller that reads one property does not pay
/// to read the others, some of which are costly, such as a polygon written out
/// as text.
///
/// A reader is `Send` but need not be `Sync`, because one that reads a results
/// instance is not safe to use from several threads at once, so the compiler
/// refuses code that shares one across threads.
pub trait IpIntelligencePropertyReader: Send {
    /// The lowercase names of the properties this reader can read. A property
    /// is identified by its position in this list.
    fn property_names(&self) -> &[String];

    /// The position of the property with the given lowercase name, or `None`
    /// when this reader cannot read it.
    fn position(&self, name: &str) -> Option<usize>;

    /// Read the property at `position` into `data` through its `set_*` methods.
    /// For a property with no value, a `set_*_no_value` method records the
    /// reason and lists the property among the keys, so the JSON builder
    /// writes it as null with the reason. Leaving `data` unchanged gives the
    /// default reason. `Err` carries the message of a read that failed.
    fn read_property(
        &self,
        position: usize,
        data: &mut IpIntelligenceDataBase,
    ) -> Result<(), String>;

    /// The position of the property each typed accessor reads, by the
    /// accessor's slot in [`TYPED_PROPERTY_NAMES`](crate::TYPED_PROPERTY_NAMES),
    /// resolved once when the reader's data set loaded, with `None` for a
    /// property the reader cannot read. A reader that resolves none gives
    /// `None`, and each typed read then looks its name up.
    fn typed_positions(&self) -> Option<&[Option<usize>]> {
        None
    }
}

/// The value one property holds, taken from the data the reader wrote it
/// into when the property was read and kept at the property's position, so
/// every read after that goes to the position and looks no name up.
#[derive(Debug, Clone)]
enum StoredValue {
    /// A plain string, which a WKT read gives as a WKT value.
    String(ValueStore<String>),
    /// A WKT value, which a string read gives as its text.
    WktString(ValueStore<WktString>),
    /// A single-precision float.
    Float(ValueStore<f32>),
    /// An integer.
    Integer(ValueStore<i32>),
    /// A boolean.
    Boolean(ValueStore<bool>),
    /// A weighted list of candidate strings.
    WeightedString(WeightedStore<String>),
    /// The reader stored nothing for the property.
    Nothing,
}

impl StoredValue {
    /// Take the value `values` holds under the lowercase name `key`, which
    /// the reader has just written there. The value moves out, because
    /// every read of the property goes to its position from here on.
    fn take(values: &mut IpIntelligenceDataBase, key: &str) -> StoredValue {
        let values = &mut values.held;
        if let Some(store) = values.strings.remove(key) {
            return StoredValue::String(store);
        }
        if let Some(store) = values.wkt_strings.remove(key) {
            return StoredValue::WktString(store);
        }
        if let Some(store) = values.floats.remove(key) {
            return StoredValue::Float(store);
        }
        if let Some(store) = values.integers.remove(key) {
            return StoredValue::Integer(store);
        }
        if let Some(store) = values.booleans.remove(key) {
            return StoredValue::Boolean(store);
        }
        match values.weighted_strings.remove(key) {
            Some(store) => StoredValue::WeightedString(store),
            None => StoredValue::Nothing,
        }
    }

    /// The reason the property has no value, when it was stored with one.
    fn no_value_message(&self) -> Option<&str> {
        let message = match self {
            StoredValue::String(ValueStore::NoValue { message })
            | StoredValue::WktString(ValueStore::NoValue { message })
            | StoredValue::Float(ValueStore::NoValue { message })
            | StoredValue::Integer(ValueStore::NoValue { message })
            | StoredValue::Boolean(ValueStore::NoValue { message })
            | StoredValue::WeightedString(WeightedStore::NoValue { message }) => message,
            _ => return None,
        };
        Some(message.as_str())
    }

    /// The value as a string, giving a WKT value as its text, as
    /// [`IpIntelligenceDataBase::string`] gives it.
    fn string(&self) -> AspectPropertyValue<String> {
        match self {
            StoredValue::String(store) => value_store_to_aspect(Some(store)),
            StoredValue::WktString(store) => value_store_converted(store),
            _ => AspectPropertyValue::empty(),
        }
    }

    /// The value as WKT, giving a string as WKT holding its text, as
    /// [`IpIntelligenceDataBase::wkt_string`] gives it.
    fn wkt_string(&self) -> AspectPropertyValue<WktString> {
        match self {
            StoredValue::WktString(store) => value_store_to_aspect(Some(store)),
            StoredValue::String(store) => value_store_converted(store),
            _ => AspectPropertyValue::empty(),
        }
    }

    /// The value as a float.
    fn float(&self) -> AspectPropertyValue<f32> {
        match self {
            StoredValue::Float(store) => value_store_to_aspect(Some(store)),
            _ => AspectPropertyValue::empty(),
        }
    }

    /// The value as an integer.
    fn integer(&self) -> AspectPropertyValue<i32> {
        match self {
            StoredValue::Integer(store) => value_store_to_aspect(Some(store)),
            _ => AspectPropertyValue::empty(),
        }
    }

    /// The value as a boolean.
    fn boolean(&self) -> AspectPropertyValue<bool> {
        match self {
            StoredValue::Boolean(store) => value_store_to_aspect(Some(store)),
            _ => AspectPropertyValue::empty(),
        }
    }

    /// The value as a weighted list, ordered high weighting first.
    fn weighted_string(&self) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
        match self {
            StoredValue::WeightedString(WeightedStore::Values(list)) => {
                AspectPropertyValue::new(list.clone())
            }
            StoredValue::WeightedString(WeightedStore::NoValue { message }) => {
                AspectPropertyValue::no_value(message.clone())
            }
            StoredValue::String(store) => value_store_weighted(store, String::clone),
            StoredValue::WktString(store) => value_store_weighted(store, |value| value.to_string()),
            StoredValue::Float(store) => value_store_weighted(store, f32::to_string),
            StoredValue::Integer(store) => value_store_weighted(store, i32::to_string),
            StoredValue::Boolean(store) => value_store_weighted(store, render_bool),
            StoredValue::Nothing => AspectPropertyValue::empty(),
        }
    }
}

/// The values an [`IpIntelligencePropertyReader`] has read, so each property is
/// read at most once.
struct DeferredValues {
    reader: Box<dyn IpIntelligencePropertyReader>,
    /// What has been read so far. No lock is taken.
    state: UnsafeCell<DeferredState>,
}

struct DeferredState {
    /// The dynamic-bag mirror of the values read so far, which the reader
    /// writes into. The typed value of each moves to `stored`.
    values: IpIntelligenceDataBase,
    /// Whether each property has been read, by position in the reader's names,
    /// with the message of the read if it failed. Empty until the first read.
    read: Vec<Option<Option<String>>>,
    /// The value of the property at each position, in the same order, so a
    /// read goes to the position and looks no name up.
    stored: Vec<StoredValue>,
}

impl DeferredValues {
    /// The position of a property in the reader's names, or `None` when the
    /// reader cannot read it.
    fn position(&self, name: &str) -> Option<usize> {
        let position = match self.reader.position(name) {
            Some(position) => Some(position),
            None if needs_lowercase(name) => self.reader.position(&key(name)),
            None => None,
        }?;
        (position < self.reader.property_names().len()).then_some(position)
    }

    /// Read the property at `position` if it has not been read, taking its
    /// value out of the data the reader wrote it into so later reads go to
    /// the position, and returning the message of the read if it failed.
    fn read(&self, state: &mut DeferredState, position: usize) -> Option<String> {
        if state.read.is_empty() {
            let count = self.reader.property_names().len();
            state.read.resize(count, None);
            state.stored.resize(count, StoredValue::Nothing);
        }
        if let Some(failure) = &state.read[position] {
            return failure.clone();
        }
        let failure = self.reader.read_property(position, &mut state.values).err();
        state.read[position] = Some(failure.clone());
        if failure.is_none() {
            let name = &self.reader.property_names()[position];
            state.stored[position] = StoredValue::take(&mut state.values, name);
        }
        failure
    }

    /// Look at the value stored for the property at `position`, and at the
    /// dynamic-bag mirror of the values read so far, after reading the
    /// property if it has not been read. `Err` carries the message of a
    /// read that failed.
    fn with<R>(
        &self,
        position: usize,
        look: impl FnOnce(&StoredValue, &IpIntelligenceDataBase) -> R,
    ) -> Result<R, String> {
        // Safety: the state is not `Sync`, so only one thread reaches it, and
        // no reference into it outlives this call.
        let state = unsafe { &mut *self.state.get() };
        if let Some(message) = self.read(state, position) {
            return Err(message);
        }
        Ok(look(&state.stored[position], &state.values))
    }

    /// The lowercase names of the properties read with a value or with a
    /// reason for none, in the reader's order whatever order they were read
    /// in, reading any not yet read.
    fn keys(&self) -> Vec<String> {
        // Safety: the state is not `Sync`, so only one thread reaches it, and
        // no reference into it outlives this call.
        let state = unsafe { &mut *self.state.get() };
        for position in 0..self.reader.property_names().len() {
            self.read(state, position);
        }
        self.reader
            .property_names()
            .iter()
            .filter(|name| state.values.held.lists(name))
            .cloned()
            .collect()
    }
}

impl Clone for DeferredValues {
    /// Read every property the reader holds, so the clone answers from what
    /// was read and shares nothing with this data. A reader is not `Clone`,
    /// and two values sharing one would not be `Send`.
    fn clone(&self) -> Self {
        let names = self.reader.property_names();
        // Safety: the state is not `Sync`, so only one thread reaches it, and
        // no reference into it outlives this call.
        let state = unsafe { &mut *self.state.get() };
        for position in 0..names.len() {
            self.read(state, position);
        }
        DeferredValues {
            reader: Box::new(ReadNames {
                positions: names
                    .iter()
                    .enumerate()
                    .map(|(position, name)| (name.clone(), position))
                    .collect(),
                names: names.to_vec(),
                typed: self.reader.typed_positions().map(<[_]>::to_vec),
            }),
            state: UnsafeCell::new(DeferredState {
                values: state.values.clone(),
                read: state.read.clone(),
                stored: state.stored.clone(),
            }),
        }
    }
}

/// The names and positions of another reader, for a clone whose properties
/// have all been read, so it never reads one.
struct ReadNames {
    names: Vec<String>,
    positions: HashMap<String, usize>,
    typed: Option<Vec<Option<usize>>>,
}

impl IpIntelligencePropertyReader for ReadNames {
    fn property_names(&self) -> &[String] {
        &self.names
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.positions.get(name).copied()
    }

    fn read_property(
        &self,
        _position: usize,
        _data: &mut IpIntelligenceDataBase,
    ) -> Result<(), String> {
        Ok(())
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
        // Safety: the state is not `Sync`, so only one thread reaches it, and
        // nothing writes it while this reads.
        let state = unsafe { &*self.state.get() };
        f.debug_struct("DeferredValues")
            .field("read", &state.read)
            .field("stored", &state.stored)
            .field("values", &state.values)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
// Concrete data
// ---------------------------------------------------------------------------

/// The values IP Intelligence data holds itself: those set on it directly,
/// with a value or with none. [`IpIntelligenceDataBase`] and
/// [`IpIntelligenceDataCloud`] each hold one, and each read is given the
/// values of the reader as well, which only an [`IpIntelligenceDataBase`] can
/// have.
#[derive(Debug, Clone)]
struct HeldValues {
    base: AspectDataBase,
    strings: BTreeMap<String, ValueStore<String>>,
    wkt_strings: BTreeMap<String, ValueStore<WktString>>,
    floats: BTreeMap<String, ValueStore<f32>>,
    integers: BTreeMap<String, ValueStore<i32>>,
    booleans: BTreeMap<String, ValueStore<bool>>,
    weighted_strings: BTreeMap<String, WeightedStore<String>>,
    /// The lowercase name of each property set with no value, in the order
    /// first set, with how many names the bag held then, so that `keys`
    /// lists it among the bag's names where it was set.
    no_value_places: Vec<(String, usize)>,
    /// The name of the data's type, which the warning for a read of a
    /// missing property gives.
    type_name: &'static str,
}

impl HeldValues {
    fn new(base: AspectDataBase, type_name: &'static str) -> Self {
        HeldValues {
            base,
            strings: BTreeMap::new(),
            wkt_strings: BTreeMap::new(),
            floats: BTreeMap::new(),
            integers: BTreeMap::new(),
            booleans: BTreeMap::new(),
            weighted_strings: BTreeMap::new(),
            no_value_places: Vec::new(),
            type_name,
        }
    }

    /// The reader, and the position of `name` in its names, when there is a
    /// reader that can read the property.
    fn readable<'d>(
        name: &str,
        deferred: Option<&'d DeferredValues>,
    ) -> Option<(&'d DeferredValues, usize)> {
        let deferred = deferred?;
        Some((deferred, deferred.position(name)?))
    }

    /// A typed value read through the reader, found by looking `name` up in
    /// the reader's table of names to positions and reading at the position
    /// it gives, or the no-value for a missing property when there is no
    /// reader that can read it.
    fn deferred_value<T>(
        &self,
        name: &str,
        deferred: Option<&DeferredValues>,
        convert: impl FnOnce(&StoredValue) -> AspectPropertyValue<T>,
    ) -> AspectPropertyValue<T> {
        match Self::readable(name, deferred) {
            Some((deferred, position)) => deferred
                .with(position, |stored, _| convert(stored))
                .unwrap_or_else(|message| AspectPropertyValue::no_value(message)),
            None => self.missing(name),
        }
    }

    /// A typed value read at the position the reader resolved for the typed
    /// accessor's `slot`, so no name is looked up, or [`None`] when
    /// something is set on the data directly, there is no reader, or the
    /// reader resolved no position for the slot. The caller then reads by
    /// name.
    fn at<T>(
        &self,
        slot: usize,
        deferred: Option<&DeferredValues>,
        convert: impl FnOnce(&StoredValue) -> AspectPropertyValue<T>,
    ) -> Option<AspectPropertyValue<T>> {
        if !self.holds_nothing_directly() {
            return None;
        }
        let deferred = deferred?;
        let position = (*deferred.reader.typed_positions()?.get(slot)?)?;
        if position >= deferred.reader.property_names().len() {
            return None;
        }
        Some(
            deferred
                .with(position, |stored, _| convert(stored))
                .unwrap_or_else(|message| AspectPropertyValue::no_value(message)),
        )
    }

    /// Whether nothing is set on the data directly, so every value comes
    /// from the reader. A value set directly takes precedence and is found
    /// by name, so a read at a position is only right when there is none.
    fn holds_nothing_directly(&self) -> bool {
        self.base.values().is_empty()
            && self.strings.is_empty()
            && self.wkt_strings.is_empty()
            && self.floats.is_empty()
            && self.integers.is_empty()
            && self.booleans.is_empty()
            && self.weighted_strings.is_empty()
    }

    /// The no-value for a property the data does not hold, carrying the
    /// reason it is missing when the engine gave a source for one, and the
    /// default no-value otherwise. A reason also logs a warning, unless the
    /// resource key lacks the product.
    fn missing<T>(&self, name: &str) -> AspectPropertyValue<T> {
        match self.base.missing_property(name, self.type_name) {
            Some(missing) => AspectPropertyValue::no_value(missing.description),
            None => AspectPropertyValue::empty(),
        }
    }

    /// Whether [`ElementData::keys`] lists the property with the lowercase
    /// name `key` among those set on the data directly, with a value or with
    /// none.
    fn lists(&self, key: &str) -> bool {
        self.base.values().get_value(key).is_some()
            || self.no_value_places.iter().any(|(placed, _)| placed == key)
    }

    /// Whether the property is set on the data directly, with or without a
    /// value, or the reader can read it.
    fn holds(&self, name: &str, deferred: Option<&DeferredValues>) -> bool {
        let key = key(name);
        self.base.values().get_value(name).is_some()
            || self.strings.contains_key(&key)
            || self.wkt_strings.contains_key(&key)
            || self.floats.contains_key(&key)
            || self.integers.contains_key(&key)
            || self.booleans.contains_key(&key)
            || self.weighted_strings.contains_key(&key)
            || Self::readable(name, deferred).is_some()
    }

    /// The message of a property recorded through one of the
    /// `set_*_no_value` setters.
    fn stored_no_value(&self, name: &str) -> Option<&str> {
        let key = if needs_lowercase(name) {
            Cow::Owned(key(name))
        } else {
            Cow::Borrowed(name)
        };
        let key = key.as_ref();
        no_value_message(self.strings.get(key))
            .or_else(|| no_value_message(self.wkt_strings.get(key)))
            .or_else(|| no_value_message(self.floats.get(key)))
            .or_else(|| no_value_message(self.integers.get(key)))
            .or_else(|| no_value_message(self.booleans.get(key)))
            .or_else(|| match self.weighted_strings.get(key) {
                Some(WeightedStore::NoValue { message }) => Some(message.as_str()),
                _ => None,
            })
    }

    // -- setters ------------------------------------------------------------

    fn set_string(&mut self, name: &str, value: String) {
        self.base.insert(name, PropertyValue::String(value.clone()));
        self.strings.insert(key(name), ValueStore::Value(value));
    }

    fn set_wkt_string(&mut self, name: &str, value: WktString) {
        self.base
            .insert(name, PropertyValue::WktString(value.clone()));
        self.wkt_strings.insert(key(name), ValueStore::Value(value));
    }

    fn set_float(&mut self, name: &str, value: f32) {
        self.base.insert(name, PropertyValue::Float(value));
        self.floats.insert(key(name), ValueStore::Value(value));
    }

    fn set_integer(&mut self, name: &str, value: i32) {
        self.base
            .insert(name, PropertyValue::Integer(i64::from(value)));
        self.integers.insert(key(name), ValueStore::Value(value));
    }

    fn set_boolean(&mut self, name: &str, value: bool) {
        self.base.insert(name, PropertyValue::Bool(value));
        self.booleans.insert(key(name), ValueStore::Value(value));
    }

    fn set_weighted_string(&mut self, name: &str, values: Vec<WeightedValue<String>>) {
        let store = WeightedStore::values(values);
        let WeightedStore::Values(list) = &store else {
            unreachable!("WeightedStore::values always returns Values");
        };
        self.base.insert(
            name,
            weighted_mirror(list, |s| PropertyValue::String(s.clone())),
        );
        self.weighted_strings.insert(key(name), store);
    }

    /// The store key for a property being set with no value, noting where
    /// [`ElementData::keys`] lists the property the first time it is set.
    fn no_value_key(&mut self, name: &str) -> String {
        let key = key(name);
        if !self
            .no_value_places
            .iter()
            .any(|(placed, _)| *placed == key)
        {
            self.no_value_places
                .push((key.clone(), self.base.values().len()));
        }
        key
    }

    // -- getters by name ----------------------------------------------------

    fn string(&self, name: &str, deferred: Option<&DeferredValues>) -> AspectPropertyValue<String> {
        let key = key(name);
        if let Some(store) = self.strings.get(&key) {
            return value_store_to_aspect(Some(store));
        }
        match self.wkt_strings.get(&key) {
            Some(store) => value_store_converted(store),
            None => self.deferred_value(name, deferred, StoredValue::string),
        }
    }

    fn wkt_string(
        &self,
        name: &str,
        deferred: Option<&DeferredValues>,
    ) -> AspectPropertyValue<WktString> {
        let key = key(name);
        if let Some(store) = self.wkt_strings.get(&key) {
            return value_store_to_aspect(Some(store));
        }
        match self.strings.get(&key) {
            Some(store) => value_store_converted(store),
            None => self.deferred_value(name, deferred, StoredValue::wkt_string),
        }
    }

    fn float(&self, name: &str, deferred: Option<&DeferredValues>) -> AspectPropertyValue<f32> {
        match self.floats.get(&key(name)) {
            Some(store) => value_store_to_aspect(Some(store)),
            None => self.deferred_value(name, deferred, StoredValue::float),
        }
    }

    fn integer(&self, name: &str, deferred: Option<&DeferredValues>) -> AspectPropertyValue<i32> {
        match self.integers.get(&key(name)) {
            Some(store) => value_store_to_aspect(Some(store)),
            None => self.deferred_value(name, deferred, StoredValue::integer),
        }
    }

    fn boolean(&self, name: &str, deferred: Option<&DeferredValues>) -> AspectPropertyValue<bool> {
        match self.booleans.get(&key(name)) {
            Some(store) => value_store_to_aspect(Some(store)),
            None => self.deferred_value(name, deferred, StoredValue::boolean),
        }
    }

    fn weighted_string(
        &self,
        name: &str,
        deferred: Option<&DeferredValues>,
    ) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
        let key = key(name);
        if let Some(store) = self.weighted_strings.get(&key) {
            return StoredValue::WeightedString(store.clone()).weighted_string();
        }
        if let Some(store) = self.strings.get(&key) {
            return value_store_weighted(store, String::clone);
        }
        if let Some(store) = self.wkt_strings.get(&key) {
            return value_store_weighted(store, |value| value.to_string());
        }
        if let Some(store) = self.floats.get(&key) {
            return value_store_weighted(store, f32::to_string);
        }
        if let Some(store) = self.integers.get(&key) {
            return value_store_weighted(store, i32::to_string);
        }
        if let Some(store) = self.booleans.get(&key) {
            return value_store_weighted(store, render_bool);
        }
        self.deferred_value(name, deferred, StoredValue::weighted_string)
    }

    // -- the dynamic bag ----------------------------------------------------

    /// The value of a property, as [`ElementData::get`] gives it.
    fn get(
        &self,
        name: &str,
        deferred: Option<&DeferredValues>,
    ) -> Result<PropertyValue, NoValueError> {
        if let Some(value) = self.base.values().get_value(name) {
            return Ok(value.clone());
        }
        // A no-value set directly is held, so it is not missing, and it takes
        // precedence over the reader, as it does in the typed getters.
        if let Some(message) = self.stored_no_value(name) {
            return Err(NoValueError::new(message));
        }
        match Self::readable(name, deferred) {
            // The value stored at the property's position holds the reason a
            // property read with no value has none, and the dynamic-bag
            // mirror holds the value of one that has.
            Some((deferred, position)) => deferred
                .with(position, |stored, values| match stored.no_value_message() {
                    Some(message) => Err(NoValueError::new(message.to_owned())),
                    None => values.get(name),
                })
                .unwrap_or_else(|message| Err(NoValueError::new(message))),
            // The property is missing, and the embedded base gives the reason.
            None => self.base.values().get(name).map_err(|absent| {
                self.base
                    .missing_property(name, self.type_name)
                    .map_or(absent, |missing| NoValueError::new(missing.description))
            }),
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
        for (name, place) in &self.no_value_places {
            // The bag only grows, so each place is at least the one before
            // and at most the bag's length.
            let place = (*place).clamp(listed, bag.len());
            keys.extend_from_slice(&bag[listed..place]);
            listed = place;
            // A value set for the same name is listed in the bag's place.
            if self.base.values().get_value(name).is_none() {
                keys.push(name.clone());
            }
        }
        keys.extend_from_slice(&bag[listed..]);
        if let Some(deferred) = deferred {
            // The reader's names are distinct, so only the names set directly
            // can repeat one of them.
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

// The strongly-typed `IpIntelligenceData` read trait and its `impl` are
// generated from the common metadata by the 51Degrees PropertyGenerator tool
// and live in the `crate::ip_intelligence_data` module. The `impl` is for
// every type that implements `sealed::AccessorReads`, being
// `IpIntelligenceDataBase` and `IpIntelligenceDataCloud`, and each generated
// accessor calls one of the getters at a typed accessor's slot below.
pub(crate) mod sealed {
    use fiftyone_pipeline_core::{WeightedValue, WktString};
    use fiftyone_pipeline_engines::{AspectData, AspectPropertyValue};

    /// The reads the generated `IpIntelligenceData` accessors make, each at
    /// its accessor's slot. Only the IP Intelligence data types of this
    /// crate implement it.
    pub trait AccessorReads: AspectData {
        /// As `IpIntelligenceDataBase::string_at`.
        fn string_at(&self, slot: usize, name: &str) -> AspectPropertyValue<String>;
        /// As `IpIntelligenceDataBase::wkt_string_at`.
        fn wkt_string_at(&self, slot: usize, name: &str) -> AspectPropertyValue<WktString>;
        /// As `IpIntelligenceDataBase::float_at`.
        fn float_at(&self, slot: usize, name: &str) -> AspectPropertyValue<f32>;
        /// As `IpIntelligenceDataBase::integer_at`.
        fn integer_at(&self, slot: usize, name: &str) -> AspectPropertyValue<i32>;
        /// As `IpIntelligenceDataBase::boolean_at`.
        fn boolean_at(&self, slot: usize, name: &str) -> AspectPropertyValue<bool>;
        /// As `IpIntelligenceDataBase::weighted_string_at`.
        fn weighted_string_at(
            &self,
            slot: usize,
            name: &str,
        ) -> AspectPropertyValue<Vec<WeightedValue<String>>>;
    }
}

/// The methods [`IpIntelligenceDataBase`] and [`IpIntelligenceDataCloud`]
/// share, for a type that holds its values in a `held` field and gives the
/// values of its reader, if it has one, from a `deferred` method.
macro_rules! shared_ip_intelligence_data {
    ($name:ident) => {
        impl $name {
            /// Borrow the embedded [`AspectDataBase`], which holds the values
            /// set on this data directly. Values a reader supplies are not in
            /// it, so read through [`ElementData`] or the typed getters to see
            /// every value.
            pub fn base(&self) -> &AspectDataBase {
                &self.held.base
            }

            /// Mutably borrow the embedded [`AspectDataBase`].
            pub fn base_mut(&mut self) -> &mut AspectDataBase {
                &mut self.held.base
            }

            /// Mark this data as having been served from a cache hit.
            pub fn set_cache_hit(&mut self) {
                self.held.base.set_cache_hit();
            }

            /// Record that another engine (by data key) also contributed to
            /// this data.
            pub fn add_engine_key(&mut self, engine_key: impl Into<String>) {
                self.held.base.add_engine_key(engine_key);
            }

            // -- plain setters ----------------------------------------------

            /// Store a plain string-valued property and its dynamic-bag
            /// mirror.
            ///
            /// This is the entry point a wrapper calls for the
            /// registered-range and textual location properties (including
            /// the IP range bounds). The property name is matched
            /// case-insensitively by the accessors and the dynamic bag.
            pub fn set_string(&mut self, name: impl AsRef<str>, value: impl Into<String>) {
                self.held.set_string(name.as_ref(), value.into());
            }

            /// Store a plain WKT property (`Areas`) and its dynamic-bag
            /// mirror, which is a [`PropertyValue::WktString`].
            pub fn set_wkt_string(&mut self, name: impl AsRef<str>, value: impl Into<WktString>) {
                self.held.set_wkt_string(name.as_ref(), value.into());
            }

            /// Store a plain single-precision float property (`Latitude`,
            /// `Longitude`) and its dynamic-bag mirror, which is a
            /// [`PropertyValue::Float`] so the value is written with a 32-bit
            /// float's own digits.
            pub fn set_float(&mut self, name: impl AsRef<str>, value: f32) {
                self.held.set_float(name.as_ref(), value);
            }

            /// Store a plain integer property (`TimeZoneOffset`,
            /// `AccuracyRadiusMin`, the diversity scores) and its dynamic-bag
            /// mirror.
            pub fn set_integer(&mut self, name: impl AsRef<str>, value: i32) {
                self.held.set_integer(name.as_ref(), value);
            }

            /// Store a plain boolean property (`IsBroadband`, `IsVPN`, `IsEu`,
            /// and the rest of the network flags) and its dynamic-bag mirror.
            pub fn set_boolean(&mut self, name: impl AsRef<str>, value: bool) {
                self.held.set_boolean(name.as_ref(), value);
            }

            /// Store a weighted string property (`CountryCodesGeographical`,
            /// `CountryCodesPopulation`, `Mcc` or
            /// `StateGeoNameIdsGeographical`) and its dynamic-bag mirror.
            ///
            /// The list is sorted high weighting first and mirrored into the
            /// dynamic bag as a [`PropertyValue::KeyValueList`] of
            /// `rawweighting`/`value` records.
            pub fn set_weighted_string(
                &mut self,
                name: impl AsRef<str>,
                values: Vec<WeightedValue<String>>,
            ) {
                self.held.set_weighted_string(name.as_ref(), values);
            }

            /// Record that a string-valued property had no value, with an
            /// explanatory message. The matching accessor then returns a
            /// no-value carrying it, and [`ElementData::keys`] lists the
            /// property.
            pub fn set_string_no_value(
                &mut self,
                name: impl AsRef<str>,
                message: impl Into<String>,
            ) {
                let key = self.held.no_value_key(name.as_ref());
                self.held.strings.insert(
                    key,
                    ValueStore::NoValue {
                        message: message.into(),
                    },
                );
            }

            /// Record that a WKT property had no value, with a message.
            pub fn set_wkt_string_no_value(
                &mut self,
                name: impl AsRef<str>,
                message: impl Into<String>,
            ) {
                let key = self.held.no_value_key(name.as_ref());
                self.held.wkt_strings.insert(
                    key,
                    ValueStore::NoValue {
                        message: message.into(),
                    },
                );
            }

            /// Record that a float-valued property had no value, with a
            /// message.
            pub fn set_float_no_value(
                &mut self,
                name: impl AsRef<str>,
                message: impl Into<String>,
            ) {
                let key = self.held.no_value_key(name.as_ref());
                self.held.floats.insert(
                    key,
                    ValueStore::NoValue {
                        message: message.into(),
                    },
                );
            }

            /// Record that an integer property had no value, with a message.
            pub fn set_integer_no_value(
                &mut self,
                name: impl AsRef<str>,
                message: impl Into<String>,
            ) {
                let key = self.held.no_value_key(name.as_ref());
                self.held.integers.insert(
                    key,
                    ValueStore::NoValue {
                        message: message.into(),
                    },
                );
            }

            /// Record that a boolean property had no value, with a message.
            pub fn set_boolean_no_value(
                &mut self,
                name: impl AsRef<str>,
                message: impl Into<String>,
            ) {
                let key = self.held.no_value_key(name.as_ref());
                self.held.booleans.insert(
                    key,
                    ValueStore::NoValue {
                        message: message.into(),
                    },
                );
            }

            /// Record that a weighted string property had no value, with a
            /// message.
            pub fn set_weighted_string_no_value(
                &mut self,
                name: impl AsRef<str>,
                message: impl Into<String>,
            ) {
                let key = self.held.no_value_key(name.as_ref());
                self.held
                    .weighted_strings
                    .insert(key, WeightedStore::no_value(message));
            }

            // -- plain getters ----------------------------------------------

            /// Read a plain string property by name, as the generated string
            /// accessors do. A WKT property reads as its text.
            pub fn string(&self, name: &str) -> AspectPropertyValue<String> {
                self.held.string(name, self.deferred())
            }

            /// Read a plain WKT property by name, as the generated WKT
            /// accessors do. A property set as a string reads as WKT holding
            /// that text.
            pub fn wkt_string(&self, name: &str) -> AspectPropertyValue<WktString> {
                self.held.wkt_string(name, self.deferred())
            }

            /// Read a plain float property by name.
            pub fn float(&self, name: &str) -> AspectPropertyValue<f32> {
                self.held.float(name, self.deferred())
            }

            /// Read a plain integer property by name.
            pub fn integer(&self, name: &str) -> AspectPropertyValue<i32> {
                self.held.integer(name, self.deferred())
            }

            /// Read a plain boolean property by name.
            pub fn boolean(&self, name: &str) -> AspectPropertyValue<bool> {
                self.held.boolean(name, self.deferred())
            }

            /// Read a property by name as a weighted list of strings.
            ///
            /// Returns [`AspectPropertyValue::NoValue`] when the property is
            /// absent or was recorded as a no-value. The list is ordered high
            /// weighting first. This is how the weighted properties
            /// (`CountryCodesGeographical`, `CountryCodesPopulation`, `Mcc`
            /// and `StateGeoNameIdsGeographical`) are read. Every other
            /// property is also exposed as a weighted value, as the IP
            /// Intelligence data model requires, being its value as text with
            /// the full weighting. A float or an integer is written as Rust
            /// writes it, which for a float is the shortest text that reads
            /// back as the same `f32` and need not be the text the data file
            /// holds.
            pub fn weighted_string(
                &self,
                name: &str,
            ) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
                self.held.weighted_string(name, self.deferred())
            }

            // -- getters at a typed accessor's slot -------------------------

            /// Read a plain string property through the slot of its typed
            /// accessor in [`TYPED_PROPERTY_NAMES`](crate::TYPED_PROPERTY_NAMES),
            /// as [`Self::string`] reads it by `name`. The generated
            /// [`IpIntelligenceData`](crate::IpIntelligenceData) accessors
            /// call this and its siblings, and each falls back to the read by
            /// name when the reader resolved no position for the slot.
            pub fn string_at(&self, slot: usize, name: &str) -> AspectPropertyValue<String> {
                self.held
                    .at(slot, self.deferred(), StoredValue::string)
                    .unwrap_or_else(|| self.string(name))
            }

            /// Read a plain WKT property through its typed accessor's slot.
            pub fn wkt_string_at(&self, slot: usize, name: &str) -> AspectPropertyValue<WktString> {
                self.held
                    .at(slot, self.deferred(), StoredValue::wkt_string)
                    .unwrap_or_else(|| self.wkt_string(name))
            }

            /// Read a plain float property through its typed accessor's slot.
            pub fn float_at(&self, slot: usize, name: &str) -> AspectPropertyValue<f32> {
                self.held
                    .at(slot, self.deferred(), StoredValue::float)
                    .unwrap_or_else(|| self.float(name))
            }

            /// Read a plain integer property through its typed accessor's
            /// slot.
            pub fn integer_at(&self, slot: usize, name: &str) -> AspectPropertyValue<i32> {
                self.held
                    .at(slot, self.deferred(), StoredValue::integer)
                    .unwrap_or_else(|| self.integer(name))
            }

            /// Read a plain boolean property through its typed accessor's
            /// slot.
            pub fn boolean_at(&self, slot: usize, name: &str) -> AspectPropertyValue<bool> {
                self.held
                    .at(slot, self.deferred(), StoredValue::boolean)
                    .unwrap_or_else(|| self.boolean(name))
            }

            /// Read a weighted string property through its typed accessor's
            /// slot.
            pub fn weighted_string_at(
                &self,
                slot: usize,
                name: &str,
            ) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
                self.held
                    .at(slot, self.deferred(), StoredValue::weighted_string)
                    .unwrap_or_else(|| self.weighted_string(name))
            }
        }

        impl sealed::AccessorReads for $name {
            fn string_at(&self, slot: usize, name: &str) -> AspectPropertyValue<String> {
                $name::string_at(self, slot, name)
            }

            fn wkt_string_at(&self, slot: usize, name: &str) -> AspectPropertyValue<WktString> {
                $name::wkt_string_at(self, slot, name)
            }

            fn float_at(&self, slot: usize, name: &str) -> AspectPropertyValue<f32> {
                $name::float_at(self, slot, name)
            }

            fn integer_at(&self, slot: usize, name: &str) -> AspectPropertyValue<i32> {
                $name::integer_at(self, slot, name)
            }

            fn boolean_at(&self, slot: usize, name: &str) -> AspectPropertyValue<bool> {
                $name::boolean_at(self, slot, name)
            }

            fn weighted_string_at(
                &self,
                slot: usize,
                name: &str,
            ) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
                $name::weighted_string_at(self, slot, name)
            }
        }

        impl AspectData for $name {
            fn engine_keys(&self) -> &[String] {
                self.held.base.engine_keys()
            }

            fn cache_hit(&self) -> bool {
                self.held.base.cache_hit()
            }
        }
    };
}

/// The IP Intelligence element data an on-premise engine gives, which reads
/// its values from the native results when they are requested.
///
/// Embeds an [`AspectDataBase`] for the standard aspect plumbing (the dynamic
/// property bag, the engine keys and the cache-hit flag) and keeps the typed
/// values in dedicated stores next to it: one plain store per value type, plus a
/// weighted store for the genuinely weighted properties. The generated
/// [`IpIntelligenceData`](crate::IpIntelligenceData) accessors read these stores
/// by name; the dynamic [`ElementData`] bag holds a mirror so string-keyed
/// lookups also work. A caller reads it through [`IP_DATA_KEY`], which gives
/// it as `&dyn IpIntelligenceData`, as it gives the
/// [`IpIntelligenceDataCloud`] a cloud engine builds, so the same code reads
/// the result of either engine.
///
/// An on-premise engine also attaches an [`IpIntelligencePropertyReader`]
/// through [`IpIntelligenceDataBase::with_reader`], and a property not set on
/// the data directly is then read from the native results the first time it is
/// requested. The reads take no lock, so the type is not `Sync`, and a member
/// of a parallel group reads it, when it was added before the group, only
/// through the `unsafe` reads of [`FlowData`](fiftyone_pipeline_core::FlowData).
///
/// A property set through the `set_*_no_value` setters is held with no value
/// and the message given with it, and listed among the keys.
///
/// A property neither set directly nor one the reader can read is missing.
/// When the engine added a
/// [`MissingPropertySource`](fiftyone_pipeline_engines::MissingPropertySource)
/// to the embedded [`AspectDataBase`], its no-value carries the reason, as
/// .NET's `PropertyMissingException` does, and each read of the property logs
/// a warning, as .NET's aspect data does.
#[derive(Debug, Clone)]
pub struct IpIntelligenceDataBase {
    held: HeldValues,
    /// The values read on request, when an engine attached a reader.
    deferred: Option<Box<DeferredValues>>,
}

impl IpIntelligenceDataBase {
    /// Create empty IP-intelligence data attributed to the engine with the given
    /// data key (typically [`IP_DATA_KEY_NAME`]).
    pub fn new(engine_key: impl Into<String>) -> Self {
        Self::from_base(AspectDataBase::new(engine_key))
    }

    /// Create IP-intelligence data wrapping an existing [`AspectDataBase`],
    /// preserving its bag, engine keys and cache-hit flag.
    pub fn from_base(base: AspectDataBase) -> Self {
        IpIntelligenceDataBase {
            held: HeldValues::new(base, "IpIntelligenceDataBase"),
            deferred: None,
        }
    }

    /// Read every property not set on this data directly from `reader` when it
    /// is first requested, keeping each value once read.
    ///
    /// A value set directly takes precedence over the reader's. Reads take no
    /// lock, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#results-instances)
    /// requires, so the data is not `Sync` and the compiler refuses code that
    /// shares it across threads. A caller that must share it wraps it in a
    /// lock of its own. A clone reads every property the reader holds, so it
    /// shares nothing with the data it was cloned from.
    pub fn with_reader(mut self, reader: impl IpIntelligencePropertyReader + 'static) -> Self {
        self.deferred = Some(Box::new(DeferredValues {
            reader: Box::new(reader),
            state: UnsafeCell::new(DeferredState {
                values: IpIntelligenceDataBase::new(IP_DATA_KEY_NAME),
                read: Vec::new(),
                stored: Vec::new(),
            }),
        }));
        self
    }

    /// The values the reader has read, when there is a reader.
    fn deferred(&self) -> Option<&DeferredValues> {
        self.deferred.as_deref()
    }
}

shared_ip_intelligence_data!(IpIntelligenceDataBase);

/// The IP Intelligence element data a cloud engine gives, which holds every
/// value the cloud response gave and reads nothing on request.
///
/// It has the methods of [`IpIntelligenceDataBase`] that build and read the
/// values, and implements [`IpIntelligenceData`](crate::IpIntelligenceData)
/// in the same way, but takes no reader. So the type is `Sync`, and a member
/// of a parallel group reads it, when it was added before the group, with
/// [`FlowData::get`](fiftyone_pipeline_core::FlowData::get) and the other
/// reads that need no `unsafe`, as it reads any other data.
///
/// [`IP_DATA_KEY`] reads it as `&dyn IpIntelligenceData`, as it reads an
/// [`IpIntelligenceDataBase`].
///
/// ```
/// use fiftyone_ip_intelligence_shared::{
///     IpIntelligenceData, IpIntelligenceDataCloud, IP_DATA_KEY_NAME,
/// };
/// use fiftyone_pipeline_core::ElementData;
///
/// let mut ip = IpIntelligenceDataCloud::new(IP_DATA_KEY_NAME);
/// ip.set_string("Country", "United Kingdom");
/// assert_eq!(ip.country().value().unwrap(), "United Kingdom");
/// assert!(ip.as_sync().is_some());
/// ```
#[derive(Debug, Clone)]
pub struct IpIntelligenceDataCloud {
    held: HeldValues,
}

impl IpIntelligenceDataCloud {
    /// Create empty IP-intelligence data attributed to the engine with the given
    /// data key (typically [`IP_DATA_KEY_NAME`]).
    pub fn new(engine_key: impl Into<String>) -> Self {
        Self::from_base(AspectDataBase::new(engine_key))
    }

    /// Create IP-intelligence data wrapping an existing [`AspectDataBase`],
    /// preserving its bag, engine keys and cache-hit flag.
    pub fn from_base(base: AspectDataBase) -> Self {
        IpIntelligenceDataCloud {
            held: HeldValues::new(base, "IpIntelligenceDataCloud"),
        }
    }

    /// Cloud data has no reader, so every read is of the values it holds.
    fn deferred(&self) -> Option<&DeferredValues> {
        None
    }
}

shared_ip_intelligence_data!(IpIntelligenceDataCloud);

/// The IP Intelligence data types of this crate that a
/// `&dyn IpIntelligenceData` can be.
enum Shipped<'a> {
    OnPremise(&'a IpIntelligenceDataBase),
    Cloud(&'a IpIntelligenceDataCloud),
    Other,
}

/// The reads by name of [`IpIntelligenceDataBase`] and
/// [`IpIntelligenceDataCloud`], for the `&dyn IpIntelligenceData` that
/// [`IP_DATA_KEY`] gives, so a caller reads by name whichever engine gave the
/// data.
///
/// For data of another type that implements
/// [`IpIntelligenceData`](crate::IpIntelligenceData), each read gives no
/// value, with the reason its accessors give by default.
impl dyn IpIntelligenceData {
    /// The data as one of the types of this crate.
    fn shipped(&self) -> Shipped<'_> {
        let data = self.as_any();
        if let Some(cloud) = data.downcast_ref::<IpIntelligenceDataCloud>() {
            return Shipped::Cloud(cloud);
        }
        match data.downcast_ref::<IpIntelligenceDataBase>() {
            Some(on_premise) => Shipped::OnPremise(on_premise),
            None => Shipped::Other,
        }
    }

    /// As [`IpIntelligenceDataBase::string`].
    pub fn string(&self, name: &str) -> AspectPropertyValue<String> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.string(name),
            Shipped::Cloud(data) => data.string(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`IpIntelligenceDataBase::wkt_string`].
    pub fn wkt_string(&self, name: &str) -> AspectPropertyValue<WktString> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.wkt_string(name),
            Shipped::Cloud(data) => data.wkt_string(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`IpIntelligenceDataBase::float`].
    pub fn float(&self, name: &str) -> AspectPropertyValue<f32> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.float(name),
            Shipped::Cloud(data) => data.float(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`IpIntelligenceDataBase::integer`].
    pub fn integer(&self, name: &str) -> AspectPropertyValue<i32> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.integer(name),
            Shipped::Cloud(data) => data.integer(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`IpIntelligenceDataBase::boolean`].
    pub fn boolean(&self, name: &str) -> AspectPropertyValue<bool> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.boolean(name),
            Shipped::Cloud(data) => data.boolean(name),
            Shipped::Other => not_provided(name),
        }
    }

    /// As [`IpIntelligenceDataBase::weighted_string`].
    pub fn weighted_string(&self, name: &str) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
        match self.shipped() {
            Shipped::OnPremise(data) => data.weighted_string(name),
            Shipped::Cloud(data) => data.weighted_string(name),
            Shipped::Other => not_provided(name),
        }
    }
}

/// The no-value a read by name gives for IP Intelligence data of a type this
/// crate does not know, as the accessors of such a type give by default.
fn not_provided<T>(name: &str) -> AspectPropertyValue<T> {
    AspectPropertyValue::no_value(format!(
        "Property '{name}' is not provided by this implementation of IpIntelligenceData."
    ))
}

/// Normalize a property name to the lowercase form used as the store key, so
/// lookups are case-insensitive like the core property bag.
fn key(name: &str) -> String {
    name.to_lowercase()
}

/// Convert an optional [`ValueStore`] into an [`AspectPropertyValue`].
///
/// A present [`ValueStore::Value`] becomes a value; a present
/// [`ValueStore::NoValue`] carries its message; an absent store (the property
/// was never set) becomes the default no-value.
fn value_store_to_aspect<T: Clone>(store: Option<&ValueStore<T>>) -> AspectPropertyValue<T> {
    match store {
        Some(ValueStore::Value(value)) => AspectPropertyValue::new(value.clone()),
        Some(ValueStore::NoValue { message }) => AspectPropertyValue::no_value(message.clone()),
        None => AspectPropertyValue::empty(),
    }
}

/// Convert a [`ValueStore`] into an [`AspectPropertyValue`] of another type,
/// for a WKT value read as a string or a string read as WKT.
fn value_store_converted<T: Clone, U: From<T>>(store: &ValueStore<T>) -> AspectPropertyValue<U> {
    match store {
        ValueStore::Value(value) => AspectPropertyValue::new(U::from(value.clone())),
        ValueStore::NoValue { message } => AspectPropertyValue::no_value(message.clone()),
    }
}

/// Expose a plain [`ValueStore`] as a weighted value, being its one value as
/// text with the full weighting, so every property is also exposed as a
/// weighted value.
fn value_store_weighted<T>(
    store: &ValueStore<T>,
    render: impl Fn(&T) -> String,
) -> AspectPropertyValue<Vec<WeightedValue<String>>> {
    match store {
        ValueStore::Value(value) => {
            AspectPropertyValue::new(vec![WeightedValue::new(u16::MAX, render(value))])
        }
        ValueStore::NoValue { message } => AspectPropertyValue::no_value(message.clone()),
    }
}

/// A boolean as the data files render it.
fn render_bool(value: &bool) -> String {
    if *value { "True" } else { "False" }.to_string()
}

/// The message of a [`ValueStore::NoValue`].
fn no_value_message<T>(store: Option<&ValueStore<T>>) -> Option<&str> {
    match store {
        Some(ValueStore::NoValue { message }) => Some(message),
        _ => None,
    }
}

impl ElementData for IpIntelligenceDataBase {
    fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
        self.held.get(name, self.deferred())
    }

    /// Whether the property is set on this data or the reader can read it.
    /// Unless the embedded [`AspectDataBase`] knows its missing properties,
    /// through a
    /// [`MissingPropertySource`](fiftyone_pipeline_engines::MissingPropertySource)
    /// or a failed cloud request, it answers `true`, as the [`AspectDataBase`]
    /// does.
    fn has_property(&self, name: &str) -> bool {
        self.held.has_property(name, self.deferred())
    }

    /// The names of the properties set on this data, with a value or with
    /// none, in the order they were first set, then those the reader reads
    /// in the same way. A property set with no value is listed so the JSON
    /// builder writes it as null with the reason, among the values where the
    /// engine set it, as .NET's data lists it. With a reader attached this
    /// reads every property not yet read, because whether a property has a
    /// value is only known once it is read.
    fn keys(&self) -> Vec<String> {
        self.held.keys(self.deferred())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl ElementData for IpIntelligenceDataCloud {
    fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
        self.held.get(name, None)
    }

    /// Whether the property is set on this data, answered as
    /// [`IpIntelligenceDataBase`] answers it.
    fn has_property(&self, name: &str) -> bool {
        self.held.has_property(name, None)
    }

    /// The names of the properties set on this data, with a value or with
    /// none, in the order they were first set, as [`IpIntelligenceDataBase`]
    /// lists them.
    fn keys(&self) -> Vec<String> {
        self.held.keys(None)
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

/// The value type a weighted property is reported as in metadata.
///
/// Weighted lists are surfaced through the dynamic bag as
/// [`PropertyValueType::KeyValueList`] (the flattened `rawweighting`/`value`
/// records), so that is the type published for a weighted property,
/// regardless of the underlying candidate type.
pub const WEIGHTED_PROPERTY_VALUE_TYPE: PropertyValueType = PropertyValueType::KeyValueList;

/// Every property name the generated model surfaces, in name order.
///
/// Derived from the generated [`GENERATED_PROPERTY_TYPES`] table. A wrapper that
/// wants to populate or iterate the full documented set (such as the on-premise
/// engine) uses this rather than hard-coding names.
pub fn generated_property_names() -> Vec<&'static str> {
    GENERATED_PROPERTY_TYPES
        .iter()
        .map(|(name, _)| *name)
        .collect()
}

/// The declared core value type for a property, looked up in the generated
/// table case-insensitively.
///
/// Returns [`None`] when the property is not one of the generated set, so a
/// caller can decide its own default (the on-premise engine treats an unknown
/// requested property as the weighted key-value-list type).
pub fn declared_property_value_type(name: &str) -> Option<PropertyValueType> {
    GENERATED_PROPERTY_TYPES
        .iter()
        .find(|(generated, _)| generated.eq_ignore_ascii_case(name))
        .map(|(_, value_type)| *value_type)
}

/// Build the core [`PropertyMetaData`] for every generated property, owned by
/// the [`IP_DATA_KEY_NAME`] element.
///
/// A wrapper that has no richer source of metadata (for example a minimal
/// on-premise configuration) can publish this set directly. Each property is
/// typed with its declared value type from the generated table.
pub fn default_property_metadata() -> Vec<PropertyMetaData> {
    GENERATED_PROPERTY_TYPES
        .iter()
        .map(|(name, value_type)| PropertyMetaData::new(*name, IP_DATA_KEY_NAME, *value_type))
        .collect()
}

/// Build the aspect [`AspectPropertyMetaData`] for every generated property,
/// wrapping [`default_property_metadata`] with empty descriptions and tiers.
pub fn default_aspect_property_metadata() -> Vec<AspectPropertyMetaData> {
    default_property_metadata()
        .into_iter()
        .map(AspectPropertyMetaData::from_core)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IpIntelligenceData;
    use fiftyone_pipeline_engines::{
        EngineDeployment, MissingPropertyReason, MissingPropertySource, DEFAULT_NO_VALUE_MESSAGE,
    };
    use std::sync::{Arc, Mutex};

    /// A small weighted string list, deliberately out of weighting order so the
    /// setter's sort is exercised.
    fn sample_countries() -> Vec<WeightedValue<String>> {
        vec![
            WeightedValue::new(20_000, "GB".to_owned()),
            WeightedValue::new(60_000, "FR".to_owned()),
            WeightedValue::new(40_000, "DE".to_owned()),
        ]
    }

    #[test]
    fn data_key_is_ip() {
        assert_eq!(IP_DATA_KEY.name(), "ip");
        assert_eq!(IP_DATA_KEY_NAME, "ip");
    }

    #[test]
    fn plain_string_accessor_round_trips() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string("Country", "United Kingdom");
        assert_eq!(data.country().value().unwrap().as_str(), "United Kingdom");
        // Case-insensitive read through the lowercase store key.
        assert_eq!(
            data.string("country").value().unwrap().as_str(),
            "United Kingdom"
        );
        // The dynamic bag mirrors the plain value, not a key-value list.
        assert_eq!(
            data.get("Country").unwrap(),
            PropertyValue::String("United Kingdom".to_owned())
        );
    }

    #[test]
    fn float_integer_and_boolean_accessors_round_trip() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_float("Latitude", 51.5);
        data.set_integer("TimeZoneOffset", 60);
        data.set_boolean("IsVPN", true);
        assert_eq!(*data.latitude().value().unwrap(), 51.5_f32);
        assert_eq!(*data.time_zone_offset().value().unwrap(), 60_i32);
        assert!(*data.is_vpn().value().unwrap());
        // The boolean is mirrored into the dynamic bag as a bool.
        assert_eq!(data.get("IsVPN").unwrap(), PropertyValue::Bool(true));
    }

    /// A float is mirrored into the dynamic bag as a 32-bit float rather than
    /// widened to a double, which would add digits it never had, and reads as
    /// a double as the double nearest the same decimal.
    #[test]
    fn a_float_is_mirrored_as_a_32_bit_float() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_float("Latitude", 18.543);
        assert_eq!(data.get("Latitude").unwrap(), PropertyValue::Float(18.543));
        assert_eq!(data.get("latitude").unwrap().as_double(), Some(18.543));
    }

    #[test]
    fn explicit_no_value_carries_message() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string_no_value("Country", "not in this tier");
        data.set_float_no_value("Latitude", "no location");
        data.set_integer_no_value("TimeZoneOffset", "no location");
        data.set_boolean_no_value("IsVPN", "not in this tier");
        assert!(data.country().value().is_err());
        assert!(data.latitude().value().is_err());
        assert!(data.time_zone_offset().value().is_err());
        assert!(data.is_vpn().value().is_err());
    }

    #[test]
    fn absent_property_is_a_no_value() {
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        assert!(data.country().value().is_err());
        assert!(data.country_codes_geographical().value().is_err());
    }

    #[test]
    fn weighted_string_accessor_orders_high_weighting_first() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_weighted_string("CountryCodesGeographical", sample_countries());
        let value = data.country_codes_geographical();
        let list = value.value().expect("a weighted list");
        // Highest weighting first: FR (60k), DE (40k), GB (20k).
        assert_eq!(list[0].value, "FR");
        assert_eq!(list[1].value, "DE");
        assert_eq!(list[2].value, "GB");
    }

    #[test]
    fn weighting_multiplier_is_zero_to_one() {
        let value = WeightedValue::new(65_535, "x".to_owned());
        assert!((value.weighting() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn weighted_dynamic_bag_mirror_is_key_value_list() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_weighted_string("CountryCodesPopulation", sample_countries());
        let bag = data.get("CountryCodesPopulation").expect("present in bag");
        match bag {
            PropertyValue::KeyValueList(records) => {
                assert_eq!(records.len(), 3);
                assert!(records[0].contains_key(WEIGHTED_RECORD_VALUE_KEY));
                assert!(records[0].contains_key(WEIGHTED_RECORD_RAW_WEIGHTING_KEY));
            }
            other => panic!("expected a key-value list, got {other:?}"),
        }
    }

    #[test]
    fn a_weighted_record_is_its_raw_weighting_and_value() {
        // .NET's property bag holds each candidate's RawWeighting and Value,
        // and its JSON writes them as rawweighting and value, with no weight.
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_weighted_string("CountryCodesPopulation", sample_countries());
        let Ok(PropertyValue::KeyValueList(records)) = data.get("CountryCodesPopulation") else {
            panic!("expected a key-value list");
        };
        let record = |raw: i64, code: &str| {
            BTreeMap::from([
                ("rawweighting".to_owned(), PropertyValue::Integer(raw)),
                ("value".to_owned(), PropertyValue::String(code.to_owned())),
            ])
        };
        assert_eq!(
            records,
            vec![
                record(60_000, "FR"),
                record(40_000, "DE"),
                record(20_000, "GB"),
            ]
        );
        assert_eq!(WEIGHTED_RECORD_RAW_WEIGHTING_KEY, "rawweighting");
        assert_eq!(WEIGHTED_RECORD_VALUE_KEY, "value");
    }

    #[test]
    fn usable_through_trait_objects() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string("CountryCode", "GB");
        let as_trait: &dyn IpIntelligenceData = &data;
        assert_eq!(as_trait.country_code().value().unwrap().as_str(), "GB");
    }

    /// The generated model weights the four properties .NET's
    /// `IIpIntelligenceData` declares as weighted lists, and no other.
    #[test]
    fn the_weighted_properties_are_the_four_dotnet_declares() {
        let weighted: Vec<&str> = GENERATED_PROPERTY_TYPES
            .iter()
            .filter(|(_, value_type)| *value_type == WEIGHTED_PROPERTY_VALUE_TYPE)
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(
            weighted,
            [
                "CountryCodesGeographical",
                "CountryCodesPopulation",
                "Mcc",
                "StateGeoNameIdsGeographical",
            ]
        );
    }

    /// The six GeoNames identifiers .NET declares as strings, and the
    /// weighted list of state identifiers, read through typed accessors.
    #[test]
    fn the_geonames_identifiers_read_through_typed_accessors() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string("ContinentGeoNameId", "6255148");
        data.set_string("CountryGeoNameId", "2635167");
        data.set_string("CountyGeoNameId", "2639842");
        data.set_string("RegisteredCountryGeoNameId", "2635167");
        data.set_string("StateGeoNameId", "6269131");
        data.set_string("TownGeoNameId", "2639577");
        data.set_weighted_string(
            "StateGeoNameIdsGeographical",
            vec![
                WeightedValue::new(13_107, "2634895".to_owned()),
                WeightedValue::new(52_428, "6269131".to_owned()),
            ],
        );
        let as_trait: &dyn IpIntelligenceData = &data;
        let value = |read: AspectPropertyValue<String>| read.value().unwrap().clone();
        assert_eq!(value(as_trait.continent_geo_name_id()), "6255148");
        assert_eq!(value(as_trait.country_geo_name_id()), "2635167");
        assert_eq!(value(as_trait.county_geo_name_id()), "2639842");
        assert_eq!(value(as_trait.registered_country_geo_name_id()), "2635167");
        assert_eq!(value(as_trait.state_geo_name_id()), "6269131");
        assert_eq!(value(as_trait.town_geo_name_id()), "2639577");
        let states = as_trait.state_geo_name_ids_geographical();
        let states: Vec<(&str, u16)> = states
            .value()
            .unwrap()
            .iter()
            .map(|state| (state.value.as_str(), state.raw_weighting))
            .collect();
        assert_eq!(states, [("6269131", 52_428), ("2634895", 13_107)]);
    }

    #[test]
    fn typed_metadata_carries_declared_types() {
        let meta = default_property_metadata();
        assert_eq!(meta.len(), GENERATED_PROPERTY_TYPES.len());
        let lat = meta.iter().find(|m| m.name == "Latitude").unwrap();
        assert_eq!(lat.value_type, PropertyValueType::Float);
        let tz = meta.iter().find(|m| m.name == "TimeZoneOffset").unwrap();
        assert_eq!(tz.value_type, PropertyValueType::Integer);
        let vpn = meta.iter().find(|m| m.name == "IsVPN").unwrap();
        assert_eq!(vpn.value_type, PropertyValueType::Bool);
        let codes = meta
            .iter()
            .find(|m| m.name == "CountryCodesGeographical")
            .unwrap();
        assert_eq!(codes.value_type, PropertyValueType::KeyValueList);
        let areas = meta.iter().find(|m| m.name == "Areas").unwrap();
        assert_eq!(areas.value_type, PropertyValueType::WktString);
    }

    #[test]
    fn a_wkt_value_reads_as_wkt_and_as_text() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_wkt_string("Areas", "POINT(2 4)");
        assert_eq!(data.areas().value().unwrap().as_str(), "POINT(2 4)");
        assert_eq!(
            data.wkt_string("areas").value().unwrap().as_str(),
            "POINT(2 4)"
        );
        assert_eq!(data.string("Areas").value().unwrap(), "POINT(2 4)");
        assert_eq!(
            data.get("Areas").unwrap(),
            PropertyValue::WktString(WktString::new("POINT(2 4)"))
        );
        assert_eq!(data.keys(), ["areas"]);
    }

    #[test]
    fn a_wkt_value_with_no_value_carries_its_reason() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_wkt_string_no_value("Areas", "no area for this range");
        assert_eq!(
            data.areas().no_value_message(),
            Some("no area for this range")
        );
        assert_eq!(
            data.string("Areas").no_value_message(),
            Some("no area for this range")
        );
        assert_eq!(
            data.wkt_string("Areas").no_value_message(),
            Some("no area for this range")
        );
        assert_eq!(
            data.get("Areas").unwrap_err().message,
            "no area for this range"
        );
        assert_eq!(data.keys(), ["areas"]);
    }

    /// A reader that stores `Areas` with `set_string` still has it read as
    /// WKT.
    #[test]
    fn an_area_set_as_a_string_reads_as_wkt() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string("Areas", "POINT(2 4)");
        assert_eq!(
            data.wkt_string("Areas").value().unwrap().as_str(),
            "POINT(2 4)"
        );
        assert_eq!(data.areas().value().unwrap(), "POINT(2 4)");
    }

    /// Gives `Areas` as WKT when it is read, as the on-premise engine's
    /// reader does.
    struct AreaReader {
        names: Vec<String>,
    }

    impl IpIntelligencePropertyReader for AreaReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.names.iter().position(|known| known == name)
        }

        fn read_property(
            &self,
            _position: usize,
            data: &mut IpIntelligenceDataBase,
        ) -> Result<(), String> {
            data.set_wkt_string("Areas", "POLYGON((1 2,3 4,5 6,1 2))");
            Ok(())
        }
    }

    /// `areas()` gives the text of the WKT value, whether the value was set
    /// on the data or read on request.
    #[test]
    fn areas_gives_the_text_of_the_wkt_value() {
        let mut set = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        set.set_wkt_string("Areas", "POLYGON((1 2,3 4,5 6,1 2))");
        let read = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(AreaReader {
            names: vec!["areas".to_owned()],
        });
        for data in [set, read] {
            let wkt = data.wkt_string("Areas");
            let wkt = wkt.value().expect("a WKT value");
            assert_eq!(data.areas().value().unwrap(), wkt.as_str());
            assert_eq!(
                data.get("Areas").unwrap(),
                PropertyValue::WktString(wkt.clone())
            );
        }
    }

    /// A reader over fixed values that counts how often each property is read.
    struct CountingReader {
        names: Vec<String>,
        reads: Arc<Mutex<BTreeMap<String, usize>>>,
    }

    impl CountingReader {
        fn new() -> (Self, Arc<Mutex<BTreeMap<String, usize>>>) {
            let reads = Arc::new(Mutex::new(BTreeMap::new()));
            let reader = CountingReader {
                names: [
                    "country",
                    "isvpn",
                    "countrycodesgeographical",
                    "region",
                    "areas",
                ]
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
                reads: Arc::clone(&reads),
            };
            (reader, reads)
        }
    }

    impl IpIntelligencePropertyReader for CountingReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.names.iter().position(|known| known == name)
        }

        fn read_property(
            &self,
            position: usize,
            data: &mut IpIntelligenceDataBase,
        ) -> Result<(), String> {
            let name = self.names[position].as_str();
            *self
                .reads
                .lock()
                .unwrap()
                .entry(name.to_owned())
                .or_insert(0) += 1;
            match name {
                "country" => data.set_string("Country", "United Kingdom"),
                "isvpn" => data.set_boolean("IsVPN", false),
                "countrycodesgeographical" => {
                    data.set_weighted_string("CountryCodesGeographical", sample_countries())
                }
                "areas" => return Err("the native read failed".to_owned()),
                _ => {}
            }
            Ok(())
        }
    }

    fn reads_of(reads: &Mutex<BTreeMap<String, usize>>, name: &str) -> usize {
        reads.lock().unwrap().get(name).copied().unwrap_or(0)
    }

    #[test]
    fn reader_reads_only_the_properties_requested() {
        let (reader, reads) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        assert_eq!(data.country().value().unwrap().as_str(), "United Kingdom");
        assert_eq!(reads_of(&reads, "country"), 1);
        assert_eq!(reads_of(&reads, "areas"), 0);
        assert_eq!(reads_of(&reads, "isvpn"), 0);
    }

    #[test]
    fn reader_reads_each_property_once() {
        let (reader, reads) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        assert!(!*data.is_vpn().value().unwrap());
        assert_eq!(data.get("ISVPN").unwrap(), PropertyValue::Bool(false));
        assert!(!*data.is_vpn().value().unwrap());
        assert_eq!(reads_of(&reads, "isvpn"), 1);
    }

    #[test]
    fn weighted_values_read_on_request_keep_their_order() {
        let (reader, _) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        let value = data.country_codes_geographical();
        let list = value.value().expect("a weighted list");
        assert_eq!(list[0].value, "FR");
        assert!(matches!(
            data.get("CountryCodesGeographical"),
            Ok(PropertyValue::KeyValueList(_))
        ));
    }

    #[test]
    fn keys_list_only_the_properties_with_a_value() {
        let (reader, reads) = CountingReader::new();
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.set_string("IpRangeStart", "192.0.2.0");
        let mut keys = data.keys();
        keys.sort();
        assert_eq!(
            keys,
            [
                "country",
                "countrycodesgeographical",
                "iprangestart",
                "isvpn"
            ]
        );
        for name in [
            "country",
            "isvpn",
            "countrycodesgeographical",
            "region",
            "areas",
        ] {
            assert_eq!(reads_of(&reads, name), 1, "{name}");
        }
    }

    /// A reader that records a reason for each property it gives no value,
    /// as the on-premise engine does.
    struct NoValueReader {
        names: Vec<String>,
    }

    impl NoValueReader {
        fn new() -> Self {
            NoValueReader {
                names: ["asn", "latitude", "countrycodespopulation", "ip", "ipv6"]
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
            }
        }
    }

    impl IpIntelligencePropertyReader for NoValueReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.names.iter().position(|known| known == name)
        }

        fn read_property(
            &self,
            position: usize,
            data: &mut IpIntelligenceDataBase,
        ) -> Result<(), String> {
            match self.names[position].as_str() {
                "asn" => data.set_string_no_value("Asn", "no asn"),
                "latitude" => data.set_float_no_value("Latitude", "no latitude"),
                "countrycodespopulation" => {
                    data.set_weighted_string_no_value("CountryCodesPopulation", "no codes")
                }
                "ip" => data.set_string("Ip", "192.0.2.1"),
                _ => data.set_string_no_value("IpV6", "no IPv6"),
            }
            Ok(())
        }
    }

    #[test]
    fn a_property_read_with_no_value_gives_its_reason_and_is_listed() {
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(NoValueReader::new());
        assert_eq!(data.asn().no_value_message(), Some("no asn"));
        assert_eq!(data.get("ASN").unwrap_err().message, "no asn");
        assert_eq!(data.latitude().no_value_message(), Some("no latitude"));
        assert_eq!(data.get("latitude").unwrap_err().message, "no latitude");
        assert_eq!(
            data.country_codes_population().no_value_message(),
            Some("no codes")
        );
        assert_eq!(
            data.get("CountryCodesPopulation").unwrap_err().message,
            "no codes"
        );
        assert_eq!(data.ip().value().unwrap().as_str(), "192.0.2.1");
        assert_eq!(data.ip_v6().no_value_message(), Some("no IPv6"));
        assert_eq!(data.get("IpV6").unwrap_err().message, "no IPv6");
        assert!(data.has_property("ipv6"));
        assert_eq!(
            data.keys(),
            ["asn", "latitude", "countrycodespopulation", "ip", "ipv6"]
        );
    }

    #[test]
    fn a_value_set_directly_wins_over_the_reader() {
        let (reader, reads) = CountingReader::new();
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.set_string("Country", "France");
        assert_eq!(data.country().value().unwrap().as_str(), "France");
        assert_eq!(
            data.get("Country").unwrap(),
            PropertyValue::String("France".to_owned())
        );
        assert_eq!(reads_of(&reads, "country"), 0);
    }

    #[test]
    fn a_no_value_set_directly_wins_over_the_reader() {
        let (reader, reads) = CountingReader::new();
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.set_string_no_value("Country", "not in this tier");
        data.set_weighted_string_no_value("CountryCodesGeographical", "no codes");
        assert_eq!(data.country().no_value_message(), Some("not in this tier"));
        assert_eq!(data.get("country").unwrap_err().message, "not in this tier");
        assert_eq!(
            data.get("COUNTRYCODESGEOGRAPHICAL").unwrap_err().message,
            "no codes"
        );
        assert_eq!(reads_of(&reads, "country"), 0);
        assert_eq!(reads_of(&reads, "countrycodesgeographical"), 0);
    }

    #[test]
    fn keys_list_a_property_set_with_no_value_where_it_was_set() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string_no_value("Town", "no location for this range");
        data.set_string("RegisteredName", "Example Networks");
        data.set_weighted_string_no_value("CountryCodesGeographical", "no codes");
        data.set_float_no_value("Latitude", "no location");
        data.set_integer_no_value("TimeZoneOffset", "no location");
        data.set_boolean_no_value("IsVPN", "not in this tier");
        data.set_string("Country", "United Kingdom");
        assert_eq!(
            data.keys(),
            [
                "town",
                "registeredname",
                "countrycodesgeographical",
                "latitude",
                "timezoneoffset",
                "isvpn",
                "country"
            ]
        );
        // The bag holds only the values.
        assert_eq!(data.base().keys(), ["registeredname", "country"]);
        assert_eq!(
            data.get("CountryCodesGeographical").unwrap_err().message,
            "no codes"
        );
    }

    #[test]
    fn a_property_set_with_no_value_is_listed_once_and_a_value_wins() {
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        data.set_string_no_value("Town", "first");
        data.set_string("Country", "United Kingdom");
        data.set_string_no_value("TOWN", "second");
        data.set_string_no_value("Region", "no region");
        data.set_string("Region", "Berkshire");
        assert_eq!(data.keys(), ["town", "country", "region"]);
        assert_eq!(data.town().no_value_message(), Some("second"));
        assert_eq!(data.region().value().unwrap().as_str(), "Berkshire");
        assert_eq!(
            data.get("region").unwrap(),
            PropertyValue::String("Berkshire".to_owned())
        );
    }

    #[test]
    fn keys_list_a_no_value_set_directly_once_with_a_reader() {
        let (reader, _) = CountingReader::new();
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.set_string_no_value("Country", "not in this tier");
        assert_eq!(
            data.keys(),
            ["country", "isvpn", "countrycodesgeographical"]
        );
        assert_eq!(data.get("Country").unwrap_err().message, "not in this tier");
    }

    #[test]
    fn a_property_without_a_value_reads_as_absent() {
        let (reader, _) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        assert!(data.region().value().is_err());
        assert!(data.get("Region").is_err());
        assert!(data.get("NotAProperty").is_err());
    }

    #[test]
    fn a_failed_read_is_a_no_value_carrying_its_message() {
        let (reader, _) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        assert_eq!(
            data.get("Areas").unwrap_err().message,
            "the native read failed"
        );
        assert_eq!(
            data.string("Areas").no_value_message(),
            Some("the native read failed")
        );
        assert_eq!(
            data.areas().no_value_message(),
            Some("the native read failed")
        );
    }

    /// The details of an engine whose metadata lists `Country` and `Region`.
    fn missing_property_source() -> Arc<MissingPropertySource> {
        let properties = ["Country", "Region"]
            .iter()
            .map(|name| {
                AspectPropertyMetaData::new(*name, IP_DATA_KEY_NAME, PropertyValueType::String)
                    .with_data_tiers(["Lite"])
            })
            .collect();
        Arc::new(
            MissingPropertySource::new(
                IP_DATA_KEY_NAME,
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
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.base_mut()
            .add_missing_property_source(Arc::clone(&source));

        // Town has an accessor, and the metadata does not list it.
        let town = source.reason("Town");
        assert_eq!(town.reason, MissingPropertyReason::DataFileUpgradeRequired);
        assert_eq!(
            data.town().no_value_message(),
            Some(town.description.as_str())
        );
        assert_eq!(data.get("Town").unwrap_err().message, town.description);

        let unknown = source.reason("NotAProperty");
        assert_eq!(unknown.reason, MissingPropertyReason::Unknown);
        assert_eq!(
            data.get("NotAProperty").unwrap_err().message,
            unknown.description
        );
        assert_eq!(
            data.string("NotAProperty").no_value_message(),
            Some(unknown.description.as_str())
        );
    }

    #[test]
    fn a_property_the_reader_reads_without_a_value_is_not_missing() {
        let (reader, _) = CountingReader::new();
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.base_mut()
            .add_missing_property_source(missing_property_source());
        assert_eq!(
            data.region().no_value_message(),
            Some(DEFAULT_NO_VALUE_MESSAGE)
        );
        assert_eq!(
            data.get("Region").unwrap_err().message,
            "No value for property 'Region'."
        );
        assert_eq!(data.country().value().unwrap().as_str(), "United Kingdom");
    }

    #[test]
    fn without_a_source_a_missing_property_is_the_default_no_value() {
        let (reader, _) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        assert_eq!(
            data.town().no_value_message(),
            Some(DEFAULT_NO_VALUE_MESSAGE)
        );
        assert_eq!(
            data.get("Town").unwrap_err().message,
            "No value for property 'Town'."
        );
    }

    #[test]
    fn a_source_lets_the_data_say_what_it_holds() {
        let (reader, reads) = CountingReader::new();
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.set_string("IpRangeStart", "192.0.2.0");
        data.set_float_no_value("AccuracyRadiusMin", "no radius for this range");
        assert!(data.has_property("Town"));

        data.base_mut()
            .add_missing_property_source(missing_property_source());
        // Set directly, set with no value, then read with a value, with none,
        // and failing.
        for name in [
            "IpRangeStart",
            "accuracyradiusmin",
            "Country",
            "Region",
            "Areas",
        ] {
            assert!(data.has_property(name), "{name}");
        }
        assert!(!data.has_property("Town"));
        assert!(!data.has_property("NotAProperty"));
        // Asking reads nothing.
        assert_eq!(reads_of(&reads, "country"), 0);
    }

    /// Reads from several threads, each holding a lock of the caller's own
    /// because the data takes none, agree and read once.
    // WebAssembly has no threads to spawn.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn reads_from_several_threads_agree_and_read_once() {
        let (reader, reads) = CountingReader::new();
        let data = Arc::new(Mutex::new(
            IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader),
        ));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let data = Arc::clone(&data);
                std::thread::spawn(move || {
                    let data = data.lock().unwrap();
                    data.country().value().unwrap().clone()
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), "United Kingdom");
        }
        assert_eq!(reads_of(&reads, "country"), 1);
    }

    /// The properties the slot reader below holds, in an order that is not
    /// the order the typed accessors are declared in.
    const SLOT_NAMES: [&str; 8] = [
        "IsVPN",
        "Asn",
        "Areas",
        "Region",
        "TimeZoneOffset",
        "CountryCodesGeographical",
        "AsnName",
        "Latitude",
    ];

    /// The same properties again with two more among them, as a data file
    /// holding a superset lists them, and in another order.
    const SLOT_NAMES_SUPERSET: [&str; 10] = [
        "Country",
        "Latitude",
        "AsnName",
        "Region",
        "CountryCodesGeographical",
        "ConnectionType",
        "TimeZoneOffset",
        "Areas",
        "Asn",
        "IsVPN",
    ];

    /// A reader that resolves each typed accessor's position once, as an
    /// engine's reader does when its data set loads, and counts the names
    /// looked up after that.
    struct SlotReader {
        /// The lowercase names of the properties this reader holds.
        names: Vec<String>,
        /// The position of each typed accessor's property.
        typed: Vec<Option<usize>>,
        /// How many names were looked up.
        lookups: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl SlotReader {
        /// A reader holding `names` in that order, resolving every typed
        /// accessor's position once.
        fn new(names: &[&str]) -> (Self, Arc<std::sync::atomic::AtomicUsize>) {
            let names: Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
            let typed = crate::TYPED_PROPERTY_NAMES
                .iter()
                .map(|name| {
                    let name = name.to_lowercase();
                    names.iter().position(|held| *held == name)
                })
                .collect();
            let lookups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let reader = SlotReader {
                names,
                typed,
                lookups: Arc::clone(&lookups),
            };
            (reader, lookups)
        }
    }

    impl IpIntelligencePropertyReader for SlotReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.lookups
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.names.iter().position(|held| held == name)
        }

        fn read_property(
            &self,
            position: usize,
            data: &mut IpIntelligenceDataBase,
        ) -> Result<(), String> {
            match self.names[position].as_str() {
                "asn" => data.set_string("Asn", "AS13335"),
                "asnname" => data.set_string_no_value("AsnName", "no name for this range"),
                "isvpn" => data.set_boolean("IsVPN", false),
                "latitude" => data.set_float("Latitude", 51.45),
                "timezoneoffset" => data.set_integer("TimeZoneOffset", 60),
                "areas" => data.set_wkt_string("Areas", "POLYGON((1 2,3 4,5 6,1 2))"),
                "countrycodesgeographical" => {
                    data.set_weighted_string("CountryCodesGeographical", sample_countries())
                }
                "region" => return Err("the native read failed".to_owned()),
                _ => {}
            }
            Ok(())
        }

        fn typed_positions(&self) -> Option<&[Option<usize>]> {
            Some(&self.typed)
        }
    }

    /// The count of names looked up so far.
    fn lookups_of(lookups: &std::sync::atomic::AtomicUsize) -> usize {
        lookups.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Every typed read of `data`, each paired with the same read by name,
    /// as text so values of different types compare together.
    fn typed_and_by_name(data: &IpIntelligenceDataBase) -> Vec<(String, String)> {
        vec![
            (
                format!("{:?}", data.asn()),
                format!("{:?}", data.string("Asn")),
            ),
            (
                format!("{:?}", data.asn_name()),
                format!("{:?}", data.string("AsnName")),
            ),
            (
                format!("{:?}", data.is_vpn()),
                format!("{:?}", data.boolean("IsVPN")),
            ),
            (
                format!("{:?}", data.latitude()),
                format!("{:?}", data.float("Latitude")),
            ),
            (
                format!("{:?}", data.time_zone_offset()),
                format!("{:?}", data.integer("TimeZoneOffset")),
            ),
            (
                format!("{:?}", data.areas()),
                format!("{:?}", data.string("Areas")),
            ),
            (
                format!("{:?}", data.country_codes_geographical()),
                format!("{:?}", data.weighted_string("CountryCodesGeographical")),
            ),
            (
                format!("{:?}", data.region()),
                format!("{:?}", data.string("Region")),
            ),
        ]
    }

    /// A typed read gives the value a read by name gives, for a value of
    /// each type, a property with no value, a read that failed and a
    /// property the reader does not hold, and looks no name up.
    #[test]
    fn a_typed_read_and_a_read_by_name_give_the_same_value_and_index() {
        let (reader, lookups) = SlotReader::new(&SLOT_NAMES);
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);

        let typed: Vec<String> = [
            format!("{:?}", data.asn()),
            format!("{:?}", data.asn_name()),
            format!("{:?}", data.is_vpn()),
            format!("{:?}", data.latitude()),
            format!("{:?}", data.time_zone_offset()),
            format!("{:?}", data.areas()),
            format!("{:?}", data.country_codes_geographical()),
            format!("{:?}", data.region()),
        ]
        .into_iter()
        .collect();
        assert_eq!(lookups_of(&lookups), 0, "a typed read looked a name up");

        assert_eq!(data.asn().value().unwrap(), "AS13335");
        assert_eq!(
            data.asn_name().no_value_message(),
            Some("no name for this range")
        );
        assert_eq!(
            data.region().no_value_message(),
            Some("the native read failed")
        );
        let pairs = typed_and_by_name(&data);
        assert_eq!(pairs.len(), typed.len());
        for (typed, (again, by_name)) in typed.iter().zip(pairs) {
            assert_eq!(*typed, again);
            assert_eq!(*typed, by_name);
        }
        // A property the reader does not hold is looked up by name, so it
        // is read after the count above.
        assert_eq!(
            format!("{:?}", data.town()),
            format!("{:?}", data.string("Town"))
        );
    }

    /// A typed read follows its property when the data set loads again with
    /// its properties in another order, or holding more of them, and still
    /// looks no name up.
    #[test]
    fn a_typed_read_follows_its_name_when_the_data_set_reloads_in_another_order() {
        let (first, first_lookups) = SlotReader::new(&SLOT_NAMES);
        let (again, again_lookups) = SlotReader::new(&SLOT_NAMES_SUPERSET);
        assert_ne!(first.typed, again.typed, "the two orders agree");
        let first = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(first);
        let again = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(again);

        let read = |data: &IpIntelligenceDataBase| {
            vec![
                format!("{:?}", data.asn()),
                format!("{:?}", data.asn_name()),
                format!("{:?}", data.is_vpn()),
                format!("{:?}", data.latitude()),
                format!("{:?}", data.time_zone_offset()),
                format!("{:?}", data.areas()),
                format!("{:?}", data.country_codes_geographical()),
                format!("{:?}", data.region()),
            ]
        };
        assert_eq!(read(&first), read(&again));
        assert_eq!(lookups_of(&first_lookups), 0, "the first looked a name up");
        assert_eq!(lookups_of(&again_lookups), 0, "the second looked a name up");
    }

    /// A value set on the data takes precedence over the reader's for a
    /// typed read as it does for a read by name.
    #[test]
    fn a_typed_read_takes_a_value_set_on_the_data_first() {
        let (reader, _) = SlotReader::new(&SLOT_NAMES);
        let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        data.set_string("Asn", "AS64496");
        assert_eq!(data.asn().value().unwrap(), "AS64496");
        assert_eq!(data.string("Asn").value().unwrap(), "AS64496");
    }

    /// Each generated accessor passes the slot of the property it reads in
    /// `TYPED_PROPERTY_NAMES`, and every slot is passed by one accessor.
    #[test]
    fn each_typed_accessor_passes_the_slot_of_its_property() {
        let source = include_str!("ip_intelligence_data.rs");
        let mut seen = vec![false; crate::TYPED_PROPERTY_NAMES.len()];
        for call in source.split("_at(").skip(1) {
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

    impl IpIntelligencePropertyReader for CellReader {
        fn property_names(&self) -> &[String] {
            &self.names
        }

        fn position(&self, name: &str) -> Option<usize> {
            self.names.iter().position(|known| known == name)
        }

        fn read_property(
            &self,
            _position: usize,
            data: &mut IpIntelligenceDataBase,
        ) -> Result<(), String> {
            self.reads.set(self.reads.get() + 1);
            data.set_string("Country", "United Kingdom");
            Ok(())
        }
    }

    /// A reader need not be `Sync`, because one that reads a results instance
    /// is not safe to use from several threads at once.
    #[test]
    fn a_reader_that_is_not_sync_backs_ip_intelligence_data() {
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(CellReader {
            names: vec!["country".to_owned()],
            reads: std::cell::Cell::new(0),
        });
        assert_eq!(data.country().value().unwrap().as_str(), "United Kingdom");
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
    /// IP Intelligence data that reads a results instance is not safe to use
    /// from several threads at once, so it is `Send` but not `Sync`, and the
    /// compiler refuses code that shares one across threads.
    #[test]
    fn it_is_send_but_not_sync() {
        assert_send::<IpIntelligenceDataBase>();
        <IpIntelligenceDataBase as AmbiguousIfSync<_>>::check();
    }

    /// A clone reads every property the reader holds, once, and answers from
    /// what was read, so it never reads through the reader again.
    #[test]
    fn a_clone_reads_every_property_once_and_keeps_the_values() {
        let (reader, reads) = CountingReader::new();
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        assert!(!*data.is_vpn().value().unwrap());
        let copy = data.clone();
        let names = [
            "country",
            "isvpn",
            "countrycodesgeographical",
            "region",
            "areas",
        ];
        for name in names {
            assert_eq!(reads_of(&reads, name), 1, "{name}");
        }
        let mut keys = data.keys();
        drop(data);
        assert_eq!(copy.country().value().unwrap().as_str(), "United Kingdom");
        assert!(!*copy.is_vpn().value().unwrap());
        assert_eq!(
            copy.country_codes_geographical().value().unwrap()[0].value,
            "FR"
        );
        let mut copy_keys = copy.keys();
        keys.sort();
        copy_keys.sort();
        assert_eq!(copy_keys, keys);
        for name in names {
            assert_eq!(reads_of(&reads, name), 1, "{name}");
        }
    }

    /// Every plain property the reader gives, as the on-premise engine's
    /// reader gives it, is also a weighted value holding its value as text
    /// with the full weighting, read by name and at its typed accessor's
    /// slot. A property with no value gives the same reason.
    #[test]
    fn plain_properties_from_a_reader_are_also_weighted_values() {
        let (reader, _) = SlotReader::new(&SLOT_NAMES);
        let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(reader);
        let pairs = |value: AspectPropertyValue<Vec<WeightedValue<String>>>| {
            value.value().ok().map(|list| {
                list.iter()
                    .map(|item| (item.value.clone(), item.raw_weighting))
                    .collect::<Vec<_>>()
            })
        };
        for (name, expected) in [
            ("Asn", "AS13335"),
            ("Areas", "POLYGON((1 2,3 4,5 6,1 2))"),
            ("Latitude", "51.45"),
            ("TimeZoneOffset", "60"),
            ("IsVPN", "False"),
        ] {
            let full = Some(vec![(expected.to_owned(), u16::MAX)]);
            assert_eq!(pairs(data.weighted_string(name)), full, "{name} by name");
            let slot = crate::TYPED_PROPERTY_NAMES
                .iter()
                .position(|typed| *typed == name)
                .expect("a typed accessor's slot");
            assert_eq!(
                pairs(data.weighted_string_at(slot, name)),
                full,
                "{name} at its slot"
            );
        }
        assert_eq!(
            data.weighted_string("AsnName").no_value_message(),
            Some("no name for this range")
        );
    }

    fn assert_sync<T: Sync>() {}

    /// Cloud IP Intelligence data holds its values and reads nothing on
    /// request, so it is `Sync` and says so, where data that can read a
    /// results instance does not.
    #[test]
    fn cloud_data_is_sync_and_says_so() {
        assert_sync::<IpIntelligenceDataCloud>();
        assert_send::<IpIntelligenceDataCloud>();
        assert!(IpIntelligenceDataCloud::new(IP_DATA_KEY_NAME)
            .as_sync()
            .is_some());
        assert!(IpIntelligenceDataBase::new(IP_DATA_KEY_NAME)
            .as_sync()
            .is_none());
    }

    /// Cloud data set the way the cloud engine sets it reads as data with no
    /// reader set the same way does.
    #[test]
    fn cloud_data_reads_as_data_with_no_reader_does() {
        let mut cloud = IpIntelligenceDataCloud::new(IP_DATA_KEY_NAME);
        let mut base = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        cloud.set_string("Country", "United Kingdom");
        base.set_string("Country", "United Kingdom");
        cloud.set_weighted_string("CountryCodesGeographical", sample_countries());
        base.set_weighted_string("CountryCodesGeographical", sample_countries());
        cloud.set_float("Latitude", 51.5);
        base.set_float("Latitude", 51.5);
        cloud.set_string_no_value("RegisteredName", "No registration for this range.");
        base.set_string_no_value("RegisteredName", "No registration for this range.");

        assert_eq!(cloud.keys(), base.keys());
        for name in [
            "Country",
            "CountryCodesGeographical",
            "Latitude",
            "RegisteredName",
            "Absent",
        ] {
            assert_eq!(
                format!("{:?}", cloud.get(name)),
                format!("{:?}", base.get(name)),
                "{name}"
            );
            assert_eq!(
                format!("{:?}", cloud.weighted_string(name)),
                format!("{:?}", base.weighted_string(name)),
                "{name}"
            );
        }
        assert_eq!(
            format!("{:?}", cloud.country_codes_geographical()),
            format!("{:?}", base.country_codes_geographical())
        );
        assert_eq!(
            cloud.registered_name().no_value_message(),
            Some("No registration for this range.")
        );
    }

    /// The shared key reads IP Intelligence data of either type as the trait
    /// both implement, and nothing of another type, and the reads by name of
    /// either are reached through the trait object it gives.
    #[test]
    fn the_shared_key_reads_either_type_and_by_name() {
        let mut base = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME);
        base.set_string("Country", "Ireland");
        let mut cloud = IpIntelligenceDataCloud::new(IP_DATA_KEY_NAME);
        cloud.set_string("Country", "United Kingdom");
        cloud.set_integer("TimeZoneOffset", 60);
        cloud.set_boolean("IsVPN", false);
        cloud.set_wkt_string("Areas", "POINT(0 51)");

        let base = IP_DATA_KEY.read(&base).expect("the key reads it");
        let cloud = IP_DATA_KEY.read(&cloud).expect("the key reads it");
        assert_eq!(base.country().value().unwrap(), "Ireland");
        assert_eq!(cloud.country().value().unwrap(), "United Kingdom");
        assert_eq!(base.string("Country").value().unwrap(), "Ireland");
        assert_eq!(cloud.string("Country").value().unwrap(), "United Kingdom");
        assert_eq!(cloud.integer("TimeZoneOffset").value().ok(), Some(&60));
        assert_eq!(cloud.boolean("IsVPN").value().ok(), Some(&false));
        assert_eq!(
            cloud.wkt_string("Areas").value().unwrap().to_string(),
            "POINT(0 51)"
        );
        assert!(!cloud.float("Latitude").has_value());
        assert_eq!(
            cloud.weighted_string("Country").value().unwrap()[0].value,
            "United Kingdom"
        );
        assert!(IP_DATA_KEY
            .read(&fiftyone_pipeline_core::MapElementData::new())
            .is_none());
    }
}
