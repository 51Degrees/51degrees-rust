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

//! The words a redemption answers with, and what each one means.

/// The creator context verdict a redemption reports, mapped from the
/// `context` string the cloud sends.
///
/// Some describe the identifier, one describes the service that checked it,
/// and the rest describe the redemption itself, being why no verdict could be
/// read this time. A string this build does not know maps to
/// [`ContextOutcome::Unreadable`], failing closed, and the raw value is kept
/// on [`RedeemResult::context_value`](crate::RedeemResult::context_value).
///
/// What happened at redemption now has its own type, [`RedemptionOutcome`],
/// read from the `status` field by
/// [`RedeemResult::outcome`](crate::RedeemResult::outcome). The four members
/// that describe the redemption rather than the identifier, being
/// [`ContextOutcome::Expired`], [`ContextOutcome::Replayed`],
/// [`ContextOutcome::Unreadable`] and [`ContextOutcome::Unconfirmed`], are
/// deprecated in favor of it. They keep working, because the cloud still
/// writes the same word to `context` on each of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContextOutcome {
    /// Every factor matched the connection the identifier was verified on.
    Verified,
    /// At least one factor did not match, and
    /// [`RedeemResult::factors`](crate::RedeemResult::factors) says which. An
    /// identifier whose signature verifies is still genuine, so this reports
    /// a moved identifier rather than a bad one.
    Mismatch,
    /// The identifier carries no creator context at all.
    NoContext,
    /// No longer reported by the service, and kept only because it has been
    /// part of this vocabulary since the other packages gained it. What used
    /// to give this answer now gives [`ContextOutcome::Misconfigured`] where
    /// the service is at fault, or [`ContextOutcome::InvalidDate`] where the
    /// identifier could not have been created.
    NotCheckable,
    /// The sealed result was presented after the service's freshness window
    /// closed.
    #[deprecated(note = "Use RedeemResult::outcome, which gives RedemptionOutcome::Expired.")]
    Expired,
    /// The sealed result had already been redeemed on this service instance.
    #[deprecated(note = "Use RedeemResult::outcome, which gives RedemptionOutcome::Replayed.")]
    Replayed,
    /// The sealed result could not be read. Every cryptographic failure gives
    /// this one answer by design, so nothing finer is available, and a
    /// `context` string this client does not recognise maps here too.
    #[deprecated(note = "Use RedeemResult::outcome, which gives RedemptionOutcome::Unreadable.")]
    Unreadable,
    /// The service could not confirm first use of the sealed result and
    /// answered 503. Not a verdict. The caller may retry.
    #[deprecated(note = "Use RedeemResult::outcome, which gives RedemptionOutcome::Unconfirmed.")]
    Unconfirmed,
    /// The service that checked the identifier could not complete the check,
    /// and the reason is that service rather than the identifier. Either it
    /// compared nothing, or it compared some factors and reports at least one
    /// as [`FactorOutcome::Misconfigured`].
    ///
    /// Nothing a caller sends can produce this, so it is a signal about the
    /// deployment. Against 51Degrees public cloud it should not occur.
    /// Against a self-hosted service it means that service is not reading the
    /// client's own connection, or is missing an engine it needs, and its own
    /// logs name the setting to change.
    Misconfigured,
    /// The identifier's creation date is one the scheme could not have
    /// produced, being in the future or before the creator context scheme
    /// began. Nothing can be created in the future and nothing existed before
    /// the first key, so this says the identifier is fabricated rather than
    /// that anything is wrong with the service.
    InvalidDate,
}

// The deprecated members keep their words, because the cloud still writes
// them to `context`.
#[allow(deprecated)]
impl ContextOutcome {
    /// Maps the cloud's `context` string, ignoring letter case, answering
    /// [`ContextOutcome::Unreadable`] for anything not known, including an
    /// absent value, so an answer this client does not understand fails
    /// closed.
    pub fn from_cloud(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("verified") => Self::Verified,
            Some("mismatch") => Self::Mismatch,
            Some("nocontext") => Self::NoContext,
            Some("notcheckable") => Self::NotCheckable,
            Some("misconfigured") => Self::Misconfigured,
            Some("invaliddate") => Self::InvalidDate,
            Some("expired") => Self::Expired,
            Some("replayed") => Self::Replayed,
            Some("unconfirmed") => Self::Unconfirmed,
            _ => Self::Unreadable,
        }
    }

    /// The word the cloud uses for this outcome, the inverse of
    /// [`ContextOutcome::from_cloud`].
    pub fn as_cloud(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Mismatch => "mismatch",
            Self::NoContext => "nocontext",
            Self::NotCheckable => "notcheckable",
            Self::Misconfigured => "misconfigured",
            Self::InvalidDate => "invaliddate",
            Self::Expired => "expired",
            Self::Replayed => "replayed",
            Self::Unconfirmed => "unconfirmed",
            Self::Unreadable => "unreadable",
        }
    }
}

/// What happened at redemption, mapped from the `status` string the cloud
/// sends with every redeem answer.
///
/// Only [`RedemptionOutcome::Success`] carries an unsealed result, being the
/// creator context verdict and, for a licence key valid for Human
/// Confidence, the [`HumanConfidence`] Value. Each of the other four says why
/// there is no verdict this time, and the cloud writes the same word to
/// `context` as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RedemptionOutcome {
    /// The sealed result was redeemed, and the verdict stands.
    Success,
    /// The sealed result is genuine, and was presented after the service's
    /// freshness window closed.
    Expired,
    /// The sealed result is genuine, and had already been redeemed.
    Replayed,
    /// The service could not confirm first use of the sealed result and
    /// answered 503. Not a verdict. The caller may retry.
    Unconfirmed,
    /// The sealed result could not be read for the 51Did, transaction and
    /// licence key given. A `status` string this client does not recognise
    /// maps here too, so an unexpected answer never reads as a success.
    Unreadable,
}

impl RedemptionOutcome {
    /// Maps the cloud's `status` string, ignoring letter case, answering
    /// [`RedemptionOutcome::Unreadable`] for anything not known, including
    /// an absent value, so an answer this client does not understand fails
    /// closed.
    pub fn from_cloud(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("success") => Self::Success,
            Some("expired") => Self::Expired,
            Some("replayed") => Self::Replayed,
            Some("unconfirmed") => Self::Unconfirmed,
            _ => Self::Unreadable,
        }
    }

    /// The word the cloud uses for this outcome, the inverse of
    /// [`RedemptionOutcome::from_cloud`].
    pub fn as_cloud(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Expired => "expired",
            Self::Replayed => "replayed",
            Self::Unconfirmed => "unconfirmed",
            Self::Unreadable => "unreadable",
        }
    }
}

/// The Human Confidence Value a 51Did carries, mapped from the
/// `humanConfidence` string a verify or redeem answer sends.
///
/// The cloud sends it only to a call that presented a licence key valid for
/// Human Confidence. Any other call gets `humanConfidenceNullReason` in its
/// place, saying why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanConfidence {
    /// High confidence that a human was using the device the 51Did was
    /// created for.
    High,
    /// Medium confidence.
    Medium,
    /// Low confidence.
    Low,
    /// The 51Did carries no Human Confidence Value. Every 51Did created
    /// before the Value was added reads as this. A `humanConfidence` word
    /// this client does not know reads as this too, so an unexpected word
    /// never reads as a Value.
    Absent,
}

impl HumanConfidence {
    /// Maps the cloud's `humanConfidence` string, ignoring letter case.
    ///
    /// `None` only when the answer carried no `humanConfidence` string. A
    /// word this client does not know is [`HumanConfidence::Absent`], so
    /// an answer that carries the field never reads as one without it.
    pub fn from_cloud(value: Option<&str>) -> Option<Self> {
        let word = value?.to_ascii_lowercase();
        Some(match word.as_str() {
            "high" => Self::High,
            "medium" => Self::Medium,
            "low" => Self::Low,
            _ => Self::Absent,
        })
    }

    /// Reads the `humanConfidence` field of a verify or redeem answer.
    /// `None` when the field is missing or JSON null. A string is read with
    /// [`HumanConfidence::from_cloud`], and any other value is
    /// [`HumanConfidence::Absent`], because the field is there.
    pub(crate) fn from_field(value: Option<&serde_json::Value>) -> Option<Self> {
        match value {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(word)) => Self::from_cloud(Some(word)),
            Some(_) => Some(Self::Absent),
        }
    }

    /// The word the cloud uses for this Value.
    pub fn as_cloud(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
            Self::Absent => "Absent",
        }
    }
}

/// The reason a verify or redeem answer gives for having no
/// [`HumanConfidence`] where the answer held neither `humanConfidence` nor
/// `humanConfidenceNullReason`, as from a remote server that predates the
/// Value, or an answer that carries no unsealed result.
pub const HUMAN_CONFIDENCE_NOT_RETURNED: &str =
    "No value: the remote server returned no Human Confidence Value. Check that the cloud \
     endpoint supports Human Confidence.";

/// The Human Confidence fields of a verify or redeem answer, read by
/// [`HumanConfidenceFields::read`] so the two answers read them the same way.
///
/// Where there is no Value there is always a reason: the server's
/// `humanConfidenceNullReason`, or [`HUMAN_CONFIDENCE_NOT_RETURNED`], as
/// the [package surface](https://github.com/51Degrees/specifications/blob/main/did-specification/package-surface.md#where-the-value-is-returned)
/// says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HumanConfidenceFields {
    /// The Value, from [`HumanConfidence::from_field`].
    pub(crate) value: Option<HumanConfidence>,
    /// The `humanConfidence` string exactly as sent.
    pub(crate) word: Option<String>,
    /// The `humanConfidenceNullReason` string exactly as sent, or
    /// [`HUMAN_CONFIDENCE_NOT_RETURNED`] where neither member was sent.
    pub(crate) null_reason: Option<String>,
}

impl Default for HumanConfidenceFields {
    /// The fields of an answer that held neither member.
    fn default() -> Self {
        Self {
            value: None,
            word: None,
            null_reason: Some(HUMAN_CONFIDENCE_NOT_RETURNED.to_owned()),
        }
    }
}

impl HumanConfidenceFields {
    /// Reads `humanConfidence` and `humanConfidenceNullReason` from an
    /// answer's JSON object.
    pub(crate) fn read(root: &serde_json::Map<String, serde_json::Value>) -> Self {
        let value = HumanConfidence::from_field(root.get("humanConfidence"));
        let null_reason = read_string(root, "humanConfidenceNullReason").map(str::to_owned);
        if value.is_none() && null_reason.is_none() {
            return Self::default();
        }
        Self {
            value,
            word: read_string(root, "humanConfidence").map(str::to_owned),
            null_reason,
        }
    }
}

/// A string field of an answer's JSON object, or `None` when the field is
/// missing or not a string.
pub(crate) fn read_string<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a str> {
    object.get(name).and_then(|v| v.as_str())
}

/// One creator context factor, named as the cloud names it in the
/// `factors` object of a redeem answer.
///
/// The operating system and the browser are each reported as a name and a
/// version. A version mismatch beside a verified name means an upgrade,
/// whilst a mismatched name means a different operating system or browser.
/// Cloud releases before 4.4.38 reported a single `browser` factor instead
/// of those four, and that name is not one of these values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Factor {
    /// The TLS handshake and HTTP/2 settings fingerprints of the
    /// connection, `transport`.
    Transport,
    /// The device hardware profile, `device`.
    Device,
    /// The network prefix of the public address the browser claims
    /// through forwarding headers, `browserip`.
    BrowserIp,
    /// The network prefix of the address the connection arrived from,
    /// `connectionip`.
    ConnectionIp,
    /// The autonomous system number, being the number of the network
    /// operator, of the connection address, `asn`.
    Asn,
    /// The operating system name, `platformname`.
    PlatformName,
    /// The operating system version, `platformversion`.
    PlatformVersion,
    /// The browser name, `browsername`.
    BrowserName,
    /// The browser version, `browserversion`.
    BrowserVersion,
}

impl Factor {
    /// Every factor, in the order the cloud documents them.
    pub const ALL: [Factor; 9] = [
        Factor::Transport,
        Factor::Device,
        Factor::BrowserIp,
        Factor::ConnectionIp,
        Factor::Asn,
        Factor::PlatformName,
        Factor::PlatformVersion,
        Factor::BrowserName,
        Factor::BrowserVersion,
    ];

    /// The key the cloud uses for this factor in the `factors` object.
    pub fn as_cloud(self) -> &'static str {
        match self {
            Self::Transport => "transport",
            Self::Device => "device",
            Self::BrowserIp => "browserip",
            Self::ConnectionIp => "connectionip",
            Self::Asn => "asn",
            Self::PlatformName => "platformname",
            Self::PlatformVersion => "platformversion",
            Self::BrowserName => "browsername",
            Self::BrowserVersion => "browserversion",
        }
    }

    /// The factor the cloud key names, or `None` for a key this client
    /// does not know, including the `browser` key earlier releases sent.
    pub fn from_cloud(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_cloud() == value)
    }
}

/// The outcome of one creator context factor, reported when the context is
/// [`ContextOutcome::Mismatch`] or [`ContextOutcome::Misconfigured`].
///
/// The factors are named by [`Factor`], being `transport`, `device`,
/// `browserip`, `connectionip`, `asn`, `platformname`, `platformversion`,
/// `browsername` and `browserversion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactorOutcome {
    /// The factor matched the verifying connection.
    Verified,
    /// The factor did not match the verifying connection.
    Mismatch,
    /// The service that checked the identifier is not configured to determine
    /// this factor, so it could not have checked it for any request.
    ///
    /// This is NOT a mismatch and must not be read as one, since the
    /// identifier says nothing about it either way. Nothing a caller sends
    /// can produce it.
    Misconfigured,
    /// The service that created the identifier recorded no value for this
    /// factor, so the identifier says nothing about it and there was nothing
    /// to compare.
    ///
    /// This is neither a mismatch nor [`FactorOutcome::Misconfigured`], which
    /// says the checking service could not determine the factor.
    NotRecorded,
}

impl FactorOutcome {
    /// Maps the cloud's factor string, ignoring letter case.
    ///
    /// `verified`, `misconfigured` and `notrecorded` are each read on their
    /// own, because none of them is a mismatch. Anything else, including a
    /// word this client does not know, is a mismatch, so an unexpected value
    /// never reads as a pass.
    ///
    /// The word is compared whatever its letter case, as .NET compares it, so
    /// `Verified` reads as [`FactorOutcome::Verified`].
    pub fn from_cloud(value: Option<&str>) -> Self {
        let Some(word) = value else {
            return Self::Mismatch;
        };
        if word.eq_ignore_ascii_case("verified") {
            Self::Verified
        } else if word.eq_ignore_ascii_case("misconfigured") {
            Self::Misconfigured
        } else if word.eq_ignore_ascii_case("notrecorded") {
            Self::NotRecorded
        } else {
            Self::Mismatch
        }
    }

    /// The word the cloud uses for this outcome.
    pub fn as_cloud(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Mismatch => "mismatch",
            Self::Misconfigured => "misconfigured",
            Self::NotRecorded => "notrecorded",
        }
    }
}

/// The signature outcome of a redemption, reported in the `signature` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SignatureOutcome {
    /// The identifier's signature is genuine.
    Verified,
    /// The signature did not verify.
    Invalid,
    /// The cloud did not report the signature, as on an expired result.
    Unknown,
}

impl SignatureOutcome {
    /// Maps the cloud's `signature` string, ignoring letter case, answering
    /// [`SignatureOutcome::Unknown`] for anything not known.
    pub fn from_cloud(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("verified") => Self::Verified,
            Some("invalid") => Self::Invalid,
            _ => Self::Unknown,
        }
    }
}

/// Why an offline signature check answered as it did.
///
/// Separated from a plain boolean because "no key covers this date" and "the
/// signature does not match" are different problems with different remedies,
/// and only the second says anything about the identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SignatureCheck {
    /// The signature is genuine under the key in force when the identifier
    /// was created.
    Verified,
    /// The signature did not match. The one answer that means the identifier
    /// should be distrusted.
    Invalid,
    /// No published key covers the identifier's creation time, so nothing was
    /// checked. An operational matter to log, never a fraud signal.
    NoKey,
    /// A key was found and could not be used, for example because the
    /// published value is not a key this build can read.
    KeyUnusable,
}
