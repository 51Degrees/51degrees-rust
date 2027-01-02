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

//! Cloud engine: replace the hard-coded star-sign logic with a call to a remote
//! service.

use std::any::Any;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use fiftyone_pipeline_core::{
    ElementData, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, NoValueError, Pipeline, PropertyMetaData, PropertyValue, PropertyValueType,
    TypedKey,
};
use pipeline_examples::star_sign::{
    parse_day_month, star_sign_for, StarSignData, STAR_SIGNS, STAR_SIGN_DATA_KEY,
    STAR_SIGN_PROPERTY, UNKNOWN_STAR_SIGN,
};

/// The links the example's output ends with.
const FIND_OUT_MORE: &[(&str, &str)] = &[
    ("Pipeline API", "https://51degrees.com/documentation/_pipeline_api__index.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-pipeline-examples-src-bin-ss-cloud.rs&utm_term=find-out-more"),
    ("Cloud service", "https://51degrees.com/documentation/_services__cloud__index.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-pipeline-examples-src-bin-ss-cloud.rs&utm_term=find-out-more"),
    ("Device Detection", "https://51degrees.com/device-detection?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-pipeline-examples-src-bin-ss-cloud.rs&utm_term=find-out-more"),
    ("IP Intelligence", "https://51degrees.com/ip-intelligence?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-pipeline-examples-src-bin-ss-cloud.rs&utm_term=find-out-more"),
];

/// The evidence key the request engine sends to the remote service.
const DATE_OF_BIRTH_EVIDENCE: &str = "date-of-birth";

/// The data key the request engine stores the raw cloud response under.
const CLOUD_RESPONSE_DATA_KEY: &str = "cloud-response";

/// The element data the request engine produces: the raw JSON payload returned by
/// the remote service.
#[derive(Debug, Clone, Default)]
struct CloudResponseData {
    inner: MapElementData,
}

impl CloudResponseData {
    /// The data key for the raw cloud response.
    const KEY: TypedKey<CloudResponseData> = TypedKey::new(CLOUD_RESPONSE_DATA_KEY);

    /// Wrap a raw JSON response string.
    fn new(json: impl Into<String>) -> Self {
        CloudResponseData {
            inner: MapElementData::new().set("json", json.into()),
        }
    }

    /// The raw JSON response, if present.
    fn json(&self) -> Option<&str> {
        self.inner.get_value("json").and_then(PropertyValue::as_str)
    }
}

impl ElementData for CloudResponseData {
    fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
        self.inner.get(name)
    }
    fn keys(&self) -> Vec<String> {
        self.inner.keys()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// The request engine: sends the date of birth to the star sign service over
/// HTTP and stores the JSON it answers.
///
/// For the 51Degrees cloud this element is the shared `CloudRequestEngine` of
/// `fiftyone_cloud_request_engine`, built with a resource key and an
/// endpoint. The 51Degrees cloud has no star sign, so this example has a
/// service and a request engine of its own. What goes in is evidence and what
/// comes out is JSON, as with the shared engine.
struct StarSignRequestEngine {
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
    service: SocketAddr,
}

impl StarSignRequestEngine {
    fn new(service: SocketAddr) -> Self {
        StarSignRequestEngine {
            filter: EvidenceKeyFilterWhitelist::new([DATE_OF_BIRTH_EVIDENCE]),
            properties: vec![PropertyMetaData::new(
                "json",
                CLOUD_RESPONSE_DATA_KEY,
                PropertyValueType::String,
            )],
            service,
        }
    }
}

impl FlowElement for StarSignRequestEngine {
    fn process(&self, data: &mut FlowData) -> Result<(), fiftyone_pipeline_core::Error> {
        let date = data
            .evidence()
            .get(DATE_OF_BIRTH_EVIDENCE)
            .unwrap_or_default()
            .to_owned();

        // Send the evidence and wait for the JSON answer. A service that cannot
        // be reached, or that answers with an error, fails the process call.
        let json = request_star_sign(self.service, &date).map_err(|error| {
            fiftyone_pipeline_core::Error::CloudRequest {
                // No status, because there is no answer to read one from.
                status_code: 0,
                retry_after_seconds: None,
                message: format!("the star sign service at {}: {error}", self.service),
            }
        })?;

        data.get_or_add(CloudResponseData::KEY, || CloudResponseData::new(json))?;
        Ok(())
    }
    fn data_key(&self) -> &str {
        CLOUD_RESPONSE_DATA_KEY
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

/// The star-sign cloud engine: turns the request engine's raw JSON into the typed
/// `starsign` property.
///
/// A cloud aspect engine does no detection itself; it reads the JSON the request
/// engine fetched and surfaces the slice of it that belongs to this aspect. That
/// is exactly what the production device-detection and IP-intelligence cloud
/// engines do, so this mirrors their shape while keeping the parsing trivial.
struct StarSignCloudEngine {
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
}

impl StarSignCloudEngine {
    const KEY: TypedKey<StarSignData> = TypedKey::new(STAR_SIGN_DATA_KEY);

    fn new() -> Self {
        StarSignCloudEngine {
            // The cloud engine reads no request evidence directly; it depends on
            // the request engine's response, so its filter is empty.
            filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            properties: vec![PropertyMetaData::new(
                STAR_SIGN_PROPERTY,
                STAR_SIGN_DATA_KEY,
                PropertyValueType::String,
            )],
        }
    }
}

impl FlowElement for StarSignCloudEngine {
    fn process(&self, data: &mut FlowData) -> Result<(), fiftyone_pipeline_core::Error> {
        // Pull the request engine's response out of the flow data and extract the
        // sign from it. The response engine ran earlier in the pipeline.
        let sign = data
            .get(CloudResponseData::KEY)
            .and_then(CloudResponseData::json)
            .and_then(extract_star_sign_from_json)
            .unwrap_or_else(|| UNKNOWN_STAR_SIGN.to_owned());

        let star_sign_data = data.get_or_add(Self::KEY, StarSignData::new)?;
        star_sign_data.set_star_sign(sign);
        Ok(())
    }
    fn data_key(&self) -> &str {
        STAR_SIGN_DATA_KEY
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

/// The longest that either end waits for the other.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Set how long a read from, or a write to, the other end may take.
fn with_timeouts(stream: TcpStream) -> io::Result<TcpStream> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

/// Ask the service for the sign of a birth date, as an HTTP POST, and return the
/// JSON it answers.
///
/// An application uses an HTTP client crate here. This request is written out
/// by hand so the example adds no dependency.
fn request_star_sign(service: SocketAddr, date: &str) -> io::Result<String> {
    let mut stream = with_timeouts(TcpStream::connect_timeout(&service, TIMEOUT)?)?;
    write!(
        stream,
        "POST /starsign HTTP/1.1\r\nHost: {service}\r\nContent-Type: text/plain\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{date}",
        date.len()
    )?;
    let (status, body) = read_message(&stream)?;
    if status.split(' ').nth(1) != Some("200") {
        return Err(io::Error::other(format!("it answered '{status}'")));
    }
    Ok(body)
}

/// Read one HTTP message, a request or an answer, as its first line and its
/// body.
fn read_message(stream: &TcpStream) -> io::Result<(String, String)> {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().map_err(io::Error::other)?;
            }
        }
    }
    let mut body = String::new();
    reader.take(length).read_to_string(&mut body)?;
    Ok((first.trim_end().to_owned(), body))
}

/// Start the star sign service, a small web service on a free port of this
/// machine, and return its address. It runs until the process ends.
fn start_star_sign_service() -> io::Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // A connection that breaks off ends that request only.
            let _ = with_timeouts(stream).and_then(answer_star_sign);
        }
    });
    Ok(address)
}

/// The service's side of one request. It works the sign out from the shared
/// table and answers in the shape the cloud uses, each element's properties
/// under its data key.
fn answer_star_sign(stream: TcpStream) -> io::Result<()> {
    let (_, date) = read_message(&stream)?;
    let sign = parse_day_month(&date)
        .and_then(|(month, day)| star_sign_for(&STAR_SIGNS, month, day))
        .unwrap_or(UNKNOWN_STAR_SIGN);
    write_answer(stream, sign)
}

/// Write the service's JSON answer.
fn write_answer(mut stream: TcpStream, sign: &str) -> io::Result<()> {
    let json = format!("{{\"starsign\":{{\"starsign\":\"{sign}\"}}}}");
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    )
}

/// Pull the `starsign` value out of the service's JSON document. A real cloud
/// engine parses the full JSON with serde; this does a minimal extraction so the
/// example carries no extra parsing machinery.
fn extract_star_sign_from_json(json: &str) -> Option<String> {
    let marker = "\"starsign\":\"";
    let start = json.rfind(marker)? + marker.len();
    let rest = &json[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

/// Options controlling one run of the example.
pub struct ExampleOptions {
    /// The birth date as a `dd/mm/yyyy` string.
    pub date_of_birth: String,
    /// The address of the star sign service. With none, the run starts the
    /// example's own service on this machine.
    pub service: Option<SocketAddr>,
}

impl Default for ExampleOptions {
    fn default() -> Self {
        ExampleOptions {
            date_of_birth: "18/12/1992".to_owned(),
            service: None,
        }
    }
}

/// Run the example: build a two-element cloud-shaped pipeline (request engine
/// then aspect engine), process a birth date and read the sign the service
/// returned.
pub fn run(options: &ExampleOptions) -> Result<()> {
    let service = match options.service {
        Some(address) => address,
        None => start_star_sign_service()?,
    };
    let pipeline: Arc<Pipeline> = Pipeline::builder()
        .add_element(Arc::new(StarSignRequestEngine::new(service)))
        .add_element(Arc::new(StarSignCloudEngine::new()))
        .build()?;

    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add(DATE_OF_BIRTH_EVIDENCE, options.date_of_birth.clone())
            .build(),
    );
    data.process()?;

    let sign = data
        .get(StarSignCloudEngine::KEY)
        .and_then(StarSignData::star_sign)
        .unwrap_or(UNKNOWN_STAR_SIGN)
        .to_owned();
    println!(
        "With a date of birth of {}, your star sign is {sign} (from the star \
         sign service at http://{service}/).",
        options.date_of_birth
    );
    Ok(())
}

/// Read an optional birth date from the command line, then run the example.
fn main() -> Result<()> {
    let mut options = ExampleOptions::default();
    if let Some(date) = std::env::args().nth(1) {
        options.date_of_birth = date;
    }
    let result = run(&options);
    examples_shared::print_find_out_more(FIND_OUT_MORE, pipeline_examples::REPOSITORIES);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_with_default_options() {
        run(&ExampleOptions::default()).expect("the cloud example should run");
    }

    /// The sign comes from the service, so there is none when the service
    /// cannot be reached.
    #[test]
    fn a_service_that_cannot_be_reached_is_an_error() {
        // The client end of an open connection holds its port, so nothing else
        // can listen on it and a connection to it is refused.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client_end = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let options = ExampleOptions {
            service: Some(client_end.local_addr().unwrap()),
            ..ExampleOptions::default()
        };
        assert!(run(&options).is_err(), "a sign came from nowhere");
    }

    /// The sign is the one the service answers, here one the shared table
    /// doesn't hold.
    #[test]
    fn surfaces_the_cloud_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let service = listener.local_addr().unwrap();
        let served = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let request = read_message(&stream).unwrap();
            write_answer(stream, "Ophiuchus").unwrap();
            request
        });
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(StarSignRequestEngine::new(service)))
            .add_element(Arc::new(StarSignCloudEngine::new()))
            .build()
            .unwrap();
        let mut data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add(DATE_OF_BIRTH_EVIDENCE, "18/12/1992")
                .build(),
        );
        data.process().unwrap();
        assert_eq!(
            data.get(StarSignCloudEngine::KEY)
                .and_then(StarSignData::star_sign),
            Some("Ophiuchus")
        );
        let (request_line, date) = served.join().unwrap();
        assert_eq!(request_line, "POST /starsign HTTP/1.1");
        assert_eq!(date, "18/12/1992");
    }

    /// Element data is read only once its element has finished, as the
    /// thread-safety specification's Element Data section requires.
    #[test]
    fn its_element_data_is_read_only_once_processed() {
        let service = start_star_sign_service().unwrap();
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(StarSignRequestEngine::new(service)))
            .add_element(Arc::new(StarSignCloudEngine::new()))
            .build()
            .unwrap();
        let mut data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add(DATE_OF_BIRTH_EVIDENCE, "18/12/1992")
                .build(),
        );
        data.process().unwrap();
        assert!(
            data.get(CloudResponseData::KEY).is_some(),
            "no cloud response data"
        );
        match data.get_or_add(CloudResponseData::KEY, || {
            unreachable!("the element added its data")
        }) {
            Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => {
                assert!(message.contains("cannot be written"), "{message}")
            }
            Err(other) => panic!("not a configuration error: {other}"),
            Ok(_) => panic!("the cloud response data was written after processing"),
        }
        assert!(
            data.get(StarSignCloudEngine::KEY).is_some(),
            "no star sign data"
        );
        match data.get_or_add(StarSignCloudEngine::KEY, || {
            unreachable!("the element added its data")
        }) {
            Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => {
                assert!(message.contains("cannot be written"), "{message}")
            }
            Err(other) => panic!("not a configuration error: {other}"),
            Ok(_) => panic!("the star sign data was written after processing"),
        }
    }
}

/* ---------------------------------------------------------------------------
 * Example: Cloud Engine (star sign from a remote service)
 *
 * This example replaces the hard-coded star-sign logic with a call to a remote
 * service. It shows the two-element shape every 51Degrees cloud integration
 * uses: a cloud request engine that talks to the network, followed by one or
 * more aspect engines that turn the response into typed properties.
 *
 * The two elements
 * ----------------
 *   1. The request engine (`StarSignRequestEngine`). It collects the relevant
 *      evidence, sends it to the service over HTTP and stores the raw JSON
 *      response in the flow data. For the 51Degrees cloud this is the shared
 *      `fiftyone_cloud_request_engine::CloudRequestEngine`, built with a resource
 *      key and an endpoint. What goes in is evidence and what comes out is JSON,
 *      in both.
 *
 *   2. The aspect engine (`StarSignCloudEngine`). It reads the JSON the request
 *      engine fetched and surfaces just the `starsign` property. It does no
 *      detection of its own. The real device-detection and IP-intelligence cloud
 *      engines work exactly this way: one request engine fetches a combined JSON
 *      response, and each aspect engine projects out its own properties.
 *
 * Why split the work in two
 * -------------------------
 * Separating the network call from the result parsing means a single cloud
 * request can serve several aspect engines (device, IP, location and so on) from
 * one round trip, and the request engine alone owns retries, caching and error
 * handling.
 *
 * The service
 * -----------
 * The 51Degrees cloud has no star sign, so the example starts a small web
 * service of its own on this machine (`start_star_sign_service`) and calls that.
 * It needs no resource key and reads no settings. A service that cannot be reached
 * is an error from `process`, not an unknown sign.
 *
 * Usage sharing
 * -------------
 * This is a console example, so it does NOT add usage sharing. The cloud service
 * itself improves from the evidence it receives; a production application can
 * additionally run the usage-sharing element (see the `usage-sharing` example).
 *
 * Running it
 * ----------
 *   cargo run -p pipeline-examples --bin ss-cloud [dd/mm/yyyy]
 *
 * With no argument it uses 18/12/1992 and prints "Sagittarius", with the address
 * of the service that gave it.
 * ------------------------------------------------------------------------- */
