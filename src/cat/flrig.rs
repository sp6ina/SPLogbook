// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Klient XML-RPC dla demona FLRig (http://www.w1hkj.com/flrig-help/)

use crate::cat::frame_log::{FrameDirection, FrameEncoding, FrameTap};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::fmt::Write as _;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::hamlib::HamlibClient;
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};

/// Wartość XML-RPC używana w parametrach i odpowiedziach.
#[derive(Debug, Clone, PartialEq)]
pub enum XmlRpcValue {
    Int(i64),
    Double(f64),
    Bool(bool),
    Str(String),
}

impl XmlRpcValue {
    /// Pobiera wartość jako liczbę całkowitą (Hz), tolerując warianty typów
    /// używane przez różne wersje FLRig (int/double/string).
    pub fn as_int(&self) -> Option<i64> {
        match self {
            XmlRpcValue::Int(v) => Some(*v),
            // `NaN` i wartości spoza zakresu rzutowane na liczbę całkowitą dałyby zmyślony wynik.
            XmlRpcValue::Double(v) => (v.is_finite() && v.abs() < 1e15).then_some(*v as i64),
            XmlRpcValue::Bool(b) => Some(i64::from(*b)),
            XmlRpcValue::Str(s) => s.trim().parse::<i64>().ok(),
        }
    }

    pub fn as_str(&self) -> Option<String> {
        match self {
            XmlRpcValue::Str(s) => Some(s.clone()),
            XmlRpcValue::Int(v) => Some(v.to_string()),
            XmlRpcValue::Double(v) => Some(v.to_string()),
            XmlRpcValue::Bool(b) => Some(if *b { "1" } else { "0" }.to_string()),
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            XmlRpcValue::Bool(b) => Some(*b),
            XmlRpcValue::Int(v) => Some(*v != 0),
            XmlRpcValue::Double(v) => Some(*v != 0.0),
            XmlRpcValue::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" | "yes" => Some(true),
                "0" | "false" | "off" | "no" => Some(false),
                _ => None,
            },
        }
    }
}

/// Żądanie XML-RPC. Budowane przez metodę `new` i łańcuchowe dodawanie parametrów.
#[derive(Debug, Clone)]
pub struct XmlRpcRequest {
    method: String,
    params: Vec<XmlRpcValue>,
}

impl XmlRpcRequest {
    pub fn new(method: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            params: Vec::new(),
        }
    }

    pub fn param_int(mut self, v: i64) -> Self {
        self.params.push(XmlRpcValue::Int(v));
        self
    }

    pub fn param_double(mut self, v: f64) -> Self {
        self.params.push(XmlRpcValue::Double(v));
        self
    }

    pub fn param_bool(mut self, v: bool) -> Self {
        self.params.push(XmlRpcValue::Bool(v));
        self
    }

    pub fn param_str(mut self, v: impl Into<String>) -> Self {
        self.params.push(XmlRpcValue::Str(v.into()));
        self
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn params(&self) -> &[XmlRpcValue] {
        &self.params
    }

    /// Serializuje żądanie do dokumentu XML-RPC, bez nagłówków HTTP.
    pub fn to_xml(&self) -> String {
        let mut out = String::from("<?xml version=\"1.0\"?>\n<methodCall>");
        let _ = write!(out, "<methodName>{}</methodName>", escape_xml(&self.method));
        if !self.params.is_empty() {
            out.push_str("<params>");
            for param in &self.params {
                out.push_str("<param>");
                out.push_str(&value_xml(param));
                out.push_str("</param>");
            }
            out.push_str("</params>");
        }
        out.push_str("</methodCall>");
        out
    }
}

/// Escapuje znaki specjalne XML w treści tekstowej.
pub use crate::core::xml::escape_xml;

fn value_xml(v: &XmlRpcValue) -> String {
    match v {
        XmlRpcValue::Int(i) => format!("<value><int>{i}</int></value>"),
        XmlRpcValue::Double(d) => {
            if d.fract() == 0.0 {
                format!("<value><double>{d:.0}</double></value>")
            } else {
                format!("<value><double>{d}</double></value>")
            }
        }
        XmlRpcValue::Bool(b) => format!("<value><boolean>{}</boolean></value>", i32::from(*b)),
        XmlRpcValue::Str(s) => format!("<value><string>{}</string></value>", escape_xml(s)),
    }
}

/// Błąd wynikający z parsowania odpowiedzi XML-RPC.
#[derive(Debug, PartialEq)]
pub struct XmlRpcFault {
    pub code: i64,
    pub message: String,
}

/// Błędy parsowania odpowiedzi XML-RPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlRpcParseError {
    Xml(String),
    Fault {
        code: i64,
        message: String,
    },
    NoValue,
    /// Odpowiedź zawiera `<value>`, choć udokumentowany kontrakt metody zwraca `nil`.
    UnexpectedValue(String),
}

impl std::fmt::Display for XmlRpcParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Xml(e) => write!(f, "XML parse error: {e}"),
            Self::Fault { code, message } => write!(f, "Fault {code}: {message}"),
            Self::NoValue => write!(f, "Empty XML-RPC response (missing <value>)"),
            Self::UnexpectedValue(value) => write!(
                f,
                "XML-RPC response carried '{value}' although the documented method returns nil"
            ),
        }
    }
}

impl std::error::Error for XmlRpcParseError {}

/// Usuwa opcjonalne nagłówki HTTP z surowej odpowiedzi i zwraca treść XML.
fn body_after_http_headers(xml: &str) -> &str {
    let trimmed_input = xml.trim_start();
    if trimmed_input.starts_with("HTTP/") {
        if let Some(idx) = trimmed_input.find("\r\n\r\n") {
            &trimmed_input[idx + 4..]
        } else if let Some(idx) = trimmed_input.find("\n\n") {
            &trimmed_input[idx + 2..]
        } else {
            trimmed_input
        }
    } else {
        trimmed_input
    }
}

/// Parsuje dokument XML-RPC (methodResponse) i zwraca pierwszą wartość
/// lub błąd `<fault>`. Obsługuje zarówno surowe XML, jak i odpowiedzi z nagłówkami HTTP.
pub fn parse_response(xml: &str) -> Result<XmlRpcValue, XmlRpcParseError> {
    let body = body_after_http_headers(xml);

    let mut reader = Reader::from_str(body);
    reader.config_mut().trim_text(true);

    let mut in_fault = false;
    let mut saw_fault = false;
    let mut fault_code: i64 = 0;
    let mut fault_msg = String::new();
    let mut value: Option<XmlRpcValue> = None;
    let mut in_value = false;
    let mut current_type = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                match name.as_str() {
                    "fault" => {
                        in_fault = true;
                        saw_fault = true;
                    }
                    "value" => {
                        in_value = true;
                        current_type.clear();
                    }
                    "int" | "i4" | "i8" => {
                        current_type = name;
                        if let Ok(txt) = read_text(&mut reader, &mut buf) {
                            if in_fault {
                                fault_code = txt.trim().parse().unwrap_or(0);
                            } else if let Ok(i) = txt.trim().parse::<i64>() {
                                value = Some(XmlRpcValue::Int(i));
                            }
                        }
                    }
                    "double" => {
                        current_type = name;
                        if let Ok(txt) = read_text(&mut reader, &mut buf)
                            && let Ok(d) = txt.trim().parse::<f64>()
                        {
                            value = Some(XmlRpcValue::Double(d));
                        }
                    }
                    "boolean" => {
                        current_type = name;
                        if let Ok(txt) = read_text(&mut reader, &mut buf) {
                            value = Some(XmlRpcValue::Bool(
                                txt.trim() == "1" || txt.trim().eq_ignore_ascii_case("true"),
                            ));
                        }
                    }
                    "string" => {
                        current_type = name;
                        if let Ok(txt) = read_text(&mut reader, &mut buf) {
                            if in_fault {
                                fault_msg = txt.trim().to_string();
                            } else {
                                value = Some(XmlRpcValue::Str(txt.trim().to_string()));
                            }
                        }
                    }
                    _ => {
                        if in_value {
                            current_type = name;
                        }
                    }
                }
            }
            Ok(Event::Text(t)) => {
                if in_value
                    && current_type.is_empty()
                    && let Ok(unescaped) = quick_xml::escape::unescape(t.as_ref())
                {
                    let txt = unescaped.trim();
                    if in_fault {
                        if fault_msg.is_empty() && !txt.is_empty() {
                            fault_msg = txt.to_string();
                        }
                    } else if value.is_none() {
                        value = Some(XmlRpcValue::Str(txt.to_string()));
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name().as_ref().to_string();
                if name == "fault" {
                    in_fault = false;
                } else if name == "value" {
                    in_value = false;
                    current_type.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(XmlRpcParseError::Xml(e.to_string())),
            _ => {}
        }
        buf.clear();
    }

    if saw_fault || fault_code != 0 || !fault_msg.is_empty() {
        return Err(XmlRpcParseError::Fault {
            code: fault_code,
            message: fault_msg,
        });
    }
    value.ok_or(XmlRpcParseError::NoValue)
}

/// Parsuje **udokumentowaną** odpowiedź `nil` (metoda o sygnaturze `n:…`).
///
/// FLRig 2.0.00 `XmlRpcServer::generateResponse(resultValue.toXml())`: metoda, która nie przypisuje
/// wyniku (`rig.set_ptt`, sygnatura `n:i`), zwraca `<methodResponse><params><param>` **bez**
/// elementu `<value>`. Taka odpowiedź jest poprawnym wynikiem wykonania komendy.
///
/// Każda wartość (`<value>`), `<fault>`, uszkodzony XML albo brak obwiedni `methodResponse` jest
/// błędem. W szczególności odpowiedź `<int>0</int>` — którą FLRig zwraca, gdy transceiver jest
/// offline albo XML-RPC jest wyłączone — oznacza, że komenda **nie** została wykonana.
pub fn parse_nil_response(xml: &str) -> Result<(), XmlRpcParseError> {
    match parse_response(xml) {
        Ok(value) => Err(XmlRpcParseError::UnexpectedValue(format!("{value:?}"))),
        Err(XmlRpcParseError::NoValue) => {
            let body = body_after_http_headers(xml).trim();
            let documented_envelope = body.starts_with("<?xml")
                && body.contains("<methodResponse>")
                && body.contains("</methodResponse>")
                && body.contains("<params>")
                && body.contains("<param>")
                && body.contains("</param>")
                && !body.contains("<value");
            if documented_envelope {
                Ok(())
            } else {
                Err(XmlRpcParseError::Xml(
                    "expected the documented nil <methodResponse> envelope".to_string(),
                ))
            }
        }
        Err(error) => Err(error),
    }
}

/// Odczytuje do końca bieżącego elementu i zwraca jego treść tekstową.
fn read_text(reader: &mut Reader<&[u8]>, buf: &mut Vec<u8>) -> Result<String, quick_xml::Error> {
    let mut txt = String::new();
    loop {
        match reader.read_event_into(buf) {
            Ok(Event::Text(t)) => txt.push_str(&quick_xml::escape::unescape(t.as_ref())?),
            Ok(Event::CData(c)) => txt.push_str(c.as_ref()),
            Ok(Event::End(_) | Event::Empty(_) | Event::Eof) => break,
            Err(e) => return Err(e),
            _ => {}
        }
        buf.clear();
    }
    Ok(txt)
}

/// Asynchroniczny klient FLRig. Łączy się po TCP i wymienia komunikaty XML-RPC.
/// Maksymalny dopuszczalny rozmiar naglowka HTTP w odpowiedzi FLRig (8 KB).
pub const MAX_FLRIG_HTTP_HEADER_BYTES: usize = 8192;

/// Maksymalny dopuszczalny rozmiar tresci XML-RPC body w odpowiedzi FLRig (64 KB).
pub const MAX_FLRIG_XMLRPC_BODY_BYTES: usize = 65536;

/// Polaczenie TCP z FLRig z trwalym buforem odbiorczym i unikalna generacja transportu.
struct FlrigConnection {
    stream: TcpStream,
    buf: Vec<u8>,
    generation: u64,
}

/// Oczekiwany kształt odpowiedzi XML-RPC (zgodny z udokumentowaną sygnaturą metody).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectedResponse {
    /// Metoda zwraca wartość (`<value>`).
    Value,
    /// Metoda ma sygnaturę `n:…` — zwraca `nil` (brak elementu `<value>`).
    Nil,
    /// Wartość albo jej brak (ustawienia).
    Setting,
}

pub struct FlrigClient {
    host: String,
    port: u16,
    timeout: Duration,
    connection: tokio::sync::Mutex<Option<FlrigConnection>>,
    generation_counter: std::sync::atomic::AtomicU64,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9): treść XML-RPC wywołania i odpowiedzi,
    /// bez nagłówków HTTP (nagłówek `Host` nie trafia do bufora).
    frame_tap: Option<FrameTap>,
}

impl FlrigClient {
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1500);

    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            timeout: Self::DEFAULT_TIMEOUT,
            connection: tokio::sync::Mutex::new(None),
            generation_counter: std::sync::atomic::AtomicU64::new(1),
            frame_tap: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(host: impl Into<String>, port: u16, timeout: Duration) -> Self {
        Self {
            host: host.into(),
            port,
            timeout,
            connection: tokio::sync::Mutex::new(None),
            generation_counter: std::sync::atomic::AtomicU64::new(1),
            frame_tap: None,
        }
    }

    /// Bezpiecznie zamyka polaczenie i czysci trwaly bufor odbiorczy.
    pub async fn disconnect(&self) {
        let mut guard = self.connection.lock().await;
        *guard = None;
    }

    /// Zwraca numer generacji aktywnego transportu TCP, o ile polaczenie jest otwarte.
    pub async fn transport_generation(&self) -> Option<u64> {
        let guard = self.connection.lock().await;
        guard.as_ref().map(|c| c.generation)
    }

    /// Zwraca dlugosc nieprzetworzonych bajtow w trwalym buforze odbiorczym.
    #[cfg(test)]
    pub(crate) async fn buffer_len(&self) -> usize {
        let guard = self.connection.lock().await;
        guard.as_ref().map_or(0, |c| c.buf.len())
    }

    /// Zwraca informacje czy transport TCP jest aktualnie otwarty.
    pub async fn is_connected(&self) -> bool {
        let guard = self.connection.lock().await;
        guard.is_some()
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
    async fn read_framed_response(
        conn: &mut FlrigConnection,
        timeout: Duration,
        endpoint: &str,
    ) -> Result<(String, bool), RigError> {
        let (header_end, sep_len) = loop {
            if let Some(pos) = conn.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break (pos, 4);
            }
            if let Some(pos) = conn.buf.windows(2).position(|w| w == b"\n\n") {
                break (pos, 2);
            }
            if conn.buf.len() > MAX_FLRIG_HTTP_HEADER_BYTES {
                return Err(RigError::Protocol {
                    detail: format!(
                        "FLRig HTTP header exceeded maximum length of {MAX_FLRIG_HTTP_HEADER_BYTES} bytes"
                    ),
                });
            }

            let mut tmp = [0u8; 4096];
            let n = match tokio::time::timeout(timeout, conn.stream.read(&mut tmp)).await {
                Ok(Ok(n)) => n,
                Ok(Err(e)) => {
                    return Err(RigError::Connect {
                        endpoint: endpoint.to_string(),
                        detail: format!("peer read error: {e}"),
                    });
                }
                Err(_) => {
                    return Err(RigError::Timeout {
                        endpoint: endpoint.to_string(),
                        operation: "read_header",
                    });
                }
            };

            if n == 0 {
                if conn.buf.is_empty() {
                    return Err(RigError::Connect {
                        endpoint: endpoint.to_string(),
                        detail: "peer closed connection before header".to_string(),
                    });
                }
                return Err(RigError::Protocol {
                    detail: "peer closed connection with truncated HTTP header".to_string(),
                });
            }

            conn.buf.extend_from_slice(&tmp[..n]);
        };

        if header_end > MAX_FLRIG_HTTP_HEADER_BYTES {
            return Err(RigError::Protocol {
                detail: format!(
                    "FLRig HTTP header size {header_end} exceeded maximum length of {MAX_FLRIG_HTTP_HEADER_BYTES} bytes"
                ),
            });
        }

        let header_bytes = &conn.buf[..header_end];
        let header_str = std::str::from_utf8(header_bytes).map_err(|_| RigError::Protocol {
            detail: "malformed non-UTF-8 HTTP header from FLRig".to_string(),
        })?;

        let mut lines = header_str.lines();
        let status_line = lines.next().ok_or_else(|| RigError::Protocol {
            detail: "empty HTTP response from FLRig".to_string(),
        })?;
        // Udokumentowana odpowiedź FLRig 2.0.00 to `HTTP/1.1 200 OK`
        // (`XmlRpcServer::generateHeader`). Każdy inny kod statusu jest błędem HTTP i kończy
        // operację fail-closed — nigdy nie jest sukcesem PTT.
        let mut status_parts = status_line.split_whitespace();
        let protocol = status_parts.next().unwrap_or_default();
        let status_code = status_parts
            .next()
            .and_then(|code| code.parse::<u16>().ok());
        if !protocol.starts_with("HTTP/1.") {
            return Err(RigError::Protocol {
                detail: format!("invalid HTTP status line: {status_line}"),
            });
        }
        match status_code {
            Some(200) => {}
            Some(code) => {
                return Err(RigError::Protocol {
                    detail: format!("FLRig HTTP error status {code}: {status_line}"),
                });
            }
            None => {
                return Err(RigError::Protocol {
                    detail: format!("malformed HTTP status line: {status_line}"),
                });
            }
        }

        let mut content_length: Option<usize> = None;
        let mut connection_close = false;

        for line in lines {
            let lower = line.to_ascii_lowercase();
            let trimmed = lower.trim();
            if let Some(val_str) = trimmed.strip_prefix("content-length:") {
                let val_str = val_str.trim();
                let val = val_str.parse::<usize>().map_err(|_| RigError::Protocol {
                    detail: format!("malformed Content-Length: {val_str}"),
                })?;
                if let Some(prev) = content_length {
                    if prev != val {
                        return Err(RigError::Protocol {
                            detail: format!(
                                "conflicting duplicate Content-Length headers: {prev} vs {val}"
                            ),
                        });
                    }
                } else {
                    content_length = Some(val);
                }
            } else if trimmed.strip_prefix("connection:").is_some() && trimmed.contains("close") {
                connection_close = true;
            }
        }

        let body_len = match content_length {
            Some(len) => {
                if len > MAX_FLRIG_XMLRPC_BODY_BYTES {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "FLRig XML-RPC body length {len} exceeds limit of {MAX_FLRIG_XMLRPC_BODY_BYTES} bytes"
                        ),
                    });
                }
                len
            }
            None => {
                return Err(RigError::Protocol {
                    detail: "missing Content-Length header in FLRig HTTP response".to_string(),
                });
            }
        };

        let body_start = header_end + sep_len;
        let total_needed = body_start
            .checked_add(body_len)
            .ok_or_else(|| RigError::Protocol {
                detail: "integer overflow calculating total needed response bytes".to_string(),
            })?;

        while conn.buf.len() < total_needed {
            let mut tmp = [0u8; 4096];
            let n = match tokio::time::timeout(timeout, conn.stream.read(&mut tmp)).await {
                Ok(Ok(n)) => n,
                Ok(Err(e)) => {
                    return Err(RigError::Connect {
                        endpoint: endpoint.to_string(),
                        detail: format!("peer read error during body: {e}"),
                    });
                }
                Err(_) => {
                    return Err(RigError::Timeout {
                        endpoint: endpoint.to_string(),
                        operation: "read_body",
                    });
                }
            };
            if n == 0 {
                return Err(RigError::Protocol {
                    detail:
                        "peer closed connection before completing response body (truncated body)"
                            .to_string(),
                });
            }
            conn.buf.extend_from_slice(&tmp[..n]);
        }

        let body_slice = &conn.buf[body_start..total_needed];
        let body_str = std::str::from_utf8(body_slice)
            .map_err(|_| RigError::Protocol {
                detail: "malformed non-UTF-8 XML-RPC body from FLRig".to_string(),
            })?
            .to_string();

        conn.buf.drain(..total_needed);

        Ok((body_str, connection_close))
    }

    /// Wysyla zadanie HTTP/1.1 XML-RPC i czyta odpowiedz z zachowaniem framingu HTTP/1.1 keep-alive.
    pub async fn call(&self, req: &XmlRpcRequest) -> Result<XmlRpcValue, RigError> {
        self.call_with(req, ExpectedResponse::Value, false)
            .await?
            .ok_or_else(|| RigError::Protocol {
                detail: "expected an XML-RPC value but the method returned nil".to_string(),
            })
    }

    /// Wywołuje metodę o udokumentowanej sygnaturze `n:…` (brak wartości zwracanej).
    ///
    /// Nigdy nie jest ponawiana: owner wymaga, aby komenda PTT nie została wysłana dwukrotnie
    /// (`NO two PTT ON`), a jedynym udokumentowanym wynikiem jest `nil`.
    pub async fn call_nil(&self, req: &XmlRpcRequest) -> Result<(), RigError> {
        self.call_with(req, ExpectedResponse::Nil, false)
            .await
            .map(|_| ())
    }

    /// Ustawienie częstotliwości albo emisji. Sygnatury podają wynik (`d:d`, `i:s`), ale według
    /// `xml_server.cxx` FLRig po ustawieniu częstotliwości nie zwraca wartości, a po ustawieniu
    /// emisji zwraca `1`. `0` znaczy, że nic nie zrobił: radio jest odłączone albo zdalne
    /// sterowanie wyłączone.
    async fn set(&self, req: &XmlRpcRequest) -> Result<(), RigError> {
        let answer = self
            .call_with(req, ExpectedResponse::Setting, false)
            .await?;
        if answer.is_some_and(|value| value.as_int() == Some(0)) {
            return Err(RigError::Protocol {
                detail: "FLRig did not execute the command: the radio is offline or remote control is switched off"
                    .to_string(),
            });
        }
        Ok(())
    }

    /// Jedna wymiana XML-RPC: żądanie i jego kompletna odpowiedź.
    ///
    /// Na czas wymiany połączenie jest wyjęte z klienta i wraca dopiero po pełnej odpowiedzi.
    /// Odpowiedzi FLRig nie mają identyfikatora, więc gniazdo z nieodebraną odpowiedzią podałoby
    /// ją następnemu zapytaniu. Błąd i przerwanie przez wywołującego (limit czasu, `select!`)
    /// zamykają je, a następna wymiana otwiera nowe. FLRig obsługuje gniazda jednym wątkiem w
    /// kolejności połączeń, więc późniejszy PTT OFF nie wyprzedzi wcześniejszego PTT ON.
    async fn call_with(
        &self,
        req: &XmlRpcRequest,
        expected: ExpectedResponse,
        repeat_on_stale_socket: bool,
    ) -> Result<Option<XmlRpcValue>, RigError> {
        let endpoint = self.endpoint();
        let xml = req.to_xml();
        let http_req = format!(
            "POST /RPC2 HTTP/1.1\r\nHost: {}:{}\r\nUser-Agent: SPLogbook\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
            self.host,
            self.port,
            xml.len(),
            xml
        );

        let mut conn_guard = self.connection.lock().await;

        // PTT (odpowiedź `nil`) nie jest ponawiane — brak dwóch PTT ON. `10B.1g` (`F-MED-05`):
        // wyjątkiem jest idempotentne PTT OFF, ale tylko po zerwaniu gniazda używanego już
        // wcześniej (wygasły keep-alive), nigdy po błędzie świeżego połączenia.
        let attempts = match expected {
            ExpectedResponse::Value | ExpectedResponse::Setting => 2,
            ExpectedResponse::Nil if repeat_on_stale_socket && conn_guard.is_some() => 2,
            ExpectedResponse::Nil => 1,
        };

        for attempt in 0..attempts {
            let mut conn = if let Some(open) = conn_guard.take() {
                open
            } else {
                let stream = tokio::time::timeout(self.timeout, TcpStream::connect(&endpoint))
                    .await
                    .map_err(|_| RigError::Timeout {
                        endpoint: endpoint.clone(),
                        operation: "connect",
                    })?
                    .map_err(|e| RigError::Connect {
                        endpoint: endpoint.clone(),
                        detail: e.to_string(),
                    })?;
                let _ = stream.set_nodelay(true);
                let generation = self
                    .generation_counter
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                FlrigConnection {
                    stream,
                    buf: Vec::new(),
                    generation,
                }
            };

            if let Some(tap) = &self.frame_tap {
                tap.record(FrameDirection::Tx, xml.as_bytes());
            }
            match tokio::time::timeout(self.timeout, conn.stream.write_all(http_req.as_bytes()))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    if attempt + 1 < attempts {
                        continue;
                    }
                    return Err(RigError::Connect {
                        endpoint: endpoint.clone(),
                        detail: "failed to send request to FLRig".to_string(),
                    });
                }
                Err(_) => {
                    return Err(RigError::Timeout {
                        endpoint: endpoint.clone(),
                        operation: "write",
                    });
                }
            }

            let read_res = Self::read_framed_response(&mut conn, self.timeout, &endpoint).await;
            match read_res {
                Ok((body, conn_close)) => {
                    if let Some(tap) = &self.frame_tap {
                        tap.record(FrameDirection::Rx, body.as_bytes());
                    }
                    let parsed = match expected {
                        ExpectedResponse::Value => parse_response(&body).map(Some),
                        ExpectedResponse::Nil => parse_nil_response(&body).map(|()| None),
                        ExpectedResponse::Setting => match parse_nil_response(&body) {
                            Ok(()) => Ok(None),
                            Err(_) => parse_response(&body).map(Some),
                        },
                    };
                    if parsed.is_ok() && !conn_close {
                        *conn_guard = Some(conn);
                    }
                    return parsed.map_err(|detail| RigError::Protocol {
                        detail: detail.to_string(),
                    });
                }
                Err(e) => {
                    if attempt + 1 < attempts && matches!(e, RigError::Connect { .. }) {
                        continue;
                    }
                    return Err(e);
                }
            }
        }

        Err(RigError::Connect {
            endpoint,
            detail: "no request was sent to FLRig".to_string(),
        })
    }

    pub async fn get_vfo_typed(&self) -> Result<u64, RigError> {
        let req = XmlRpcRequest::new("rig.get_vfo");
        self.call(&req)
            .await?
            .as_int()
            .and_then(|hz| u64::try_from(hz).ok())
            .ok_or_else(|| RigError::Protocol {
                detail: "invalid frequency value in FLRig response".to_string(),
            })
    }

    pub async fn set_vfo_typed(&self, hz: u64) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_vfo").param_double(hz as f64);
        self.set(&req).await
    }

    pub async fn get_mode_typed(&self) -> Result<String, RigError> {
        let req = XmlRpcRequest::new("rig.get_mode");
        self.call(&req)
            .await?
            .as_str()
            .ok_or_else(|| RigError::Protocol {
                detail: "invalid mode value in FLRig response".to_string(),
            })
    }

    pub async fn set_vfo_b_typed(&self, hz: u64) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_vfoB").param_double(hz as f64);
        self.set(&req).await
    }

    pub async fn get_vfo_a_typed(&self) -> Result<u64, RigError> {
        let req = XmlRpcRequest::new("rig.get_vfoA");
        self.call(&req)
            .await?
            .as_int()
            .and_then(|hz| u64::try_from(hz).ok())
            .ok_or_else(|| RigError::Protocol {
                detail: "invalid frequency value in FLRig get_vfoA response".to_string(),
            })
    }

    pub async fn get_vfo_b_typed(&self) -> Result<u64, RigError> {
        let req = XmlRpcRequest::new("rig.get_vfoB");
        self.call(&req)
            .await?
            .as_int()
            .and_then(|hz| u64::try_from(hz).ok())
            .ok_or_else(|| RigError::Protocol {
                detail: "invalid frequency value in FLRig get_vfoB response".to_string(),
            })
    }

    pub async fn set_split_typed(&self, split: bool) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_split").param_int(i64::from(split));
        self.call_nil(&req).await
    }

    pub async fn get_split_typed(&self) -> Result<bool, RigError> {
        let req = XmlRpcRequest::new("rig.get_split");
        self.call(&req)
            .await?
            .as_bool()
            .ok_or_else(|| RigError::Protocol {
                detail: "invalid split value in FLRig response".to_string(),
            })
    }

    pub async fn set_power_typed(&self, watts: f32) -> Result<(), RigError> {
        let power_int = if watts.is_finite() {
            watts.round().clamp(0.0, 1000.0) as i64
        } else {
            0
        };
        let req = XmlRpcRequest::new("rig.set_power").param_int(power_int);
        self.call_nil(&req).await
    }

    /// `rig.set_AB` zna tylko `A` i `B`; każdą inną nazwę FLRig pomija bez błędu.
    pub async fn set_vfo_str_typed(&self, vfo: &str) -> Result<(), RigError> {
        let name = if crate::cat::rig::is_vfo_b(vfo) {
            "B"
        } else {
            "A"
        };
        let req = XmlRpcRequest::new("rig.set_AB").param_str(name);
        self.call_nil(&req).await
    }

    /// `true`, gdy FLRig pracuje na VFO B (`rig.get_AB`).
    pub async fn get_on_vfo_b_typed(&self) -> Result<bool, RigError> {
        let req = XmlRpcRequest::new("rig.get_AB");
        match self.call(&req).await?.as_str().as_deref() {
            Some("A") => Ok(false),
            Some("B") => Ok(true),
            _ => Err(RigError::Protocol {
                detail: "invalid VFO name in FLRig response".to_string(),
            }),
        }
    }

    pub async fn set_vfo_a_typed(&self, hz: u64) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_vfoA").param_double(hz as f64);
        self.set(&req).await
    }

    pub async fn set_mode_b_typed(&self, mode: &str) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_modeB").param_str(mode);
        self.set(&req).await
    }

    pub async fn get_mode_b_typed(&self) -> Result<String, RigError> {
        let req = XmlRpcRequest::new("rig.get_modeB");
        self.call(&req)
            .await?
            .as_str()
            .ok_or_else(|| RigError::Protocol {
                detail: "invalid mode value in FLRig get_modeB response".to_string(),
            })
    }

    pub async fn set_mode_typed(&self, mode: &str) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_mode").param_str(mode);
        self.set(&req).await
    }

    pub async fn get_ptt_typed(&self) -> Result<bool, RigError> {
        let req = XmlRpcRequest::new("rig.get_ptt");
        match self.call(&req).await? {
            // Udokumentowana sygnatura `i:n`: `result = int(PTT)`.
            XmlRpcValue::Int(0) => Ok(false),
            XmlRpcValue::Int(1) => Ok(true),
            XmlRpcValue::Int(other) => Err(RigError::Protocol {
                detail: format!("rig.get_ptt returned an undocumented PTT value: {other}"),
            }),
            other => Err(RigError::Protocol {
                detail: format!(
                    "rig.get_ptt is documented as i:n; undocumented response type: {other:?}"
                ),
            }),
        }
    }

    /// `rig.set_ptt` — udokumentowana sygnatura `n:i`: jeden parametr `<int>` (1 = ON, 0 = OFF),
    /// brak wartości zwracanej.
    ///
    /// Wartość `int` jest zgodna z implementacją FLRig 2.0.00 (`PTT = int(params[0]);`).
    /// Nie istnieje fallback boolean↔int: błąd typu kończy operację fail-closed.
    pub async fn set_ptt_typed(&self, ptt: bool) -> Result<(), RigError> {
        let req = XmlRpcRequest::new("rig.set_ptt").param_int(i64::from(ptt));
        self.call_with(&req, ExpectedResponse::Nil, !ptt)
            .await
            .map(|_| ())
    }

    pub async fn get_smeter_typed(&self) -> Result<f32, RigError> {
        let req = XmlRpcRequest::new("rig.get_smeter");
        let val = self.call(&req).await?;
        match val {
            XmlRpcValue::Double(d) => Ok(d as f32),
            XmlRpcValue::Int(i) => Ok(i as f32),
            XmlRpcValue::Str(s) => s.trim().parse::<f32>().map_err(|_| RigError::Protocol {
                detail: "invalid S-meter numeric string in FLRig response".to_string(),
            }),
            XmlRpcValue::Bool(_) => Err(RigError::Protocol {
                detail: "unexpected boolean value for S-meter in FLRig response".to_string(),
            }),
        }
    }

    /// Częstotliwość aktywnego VFO w Hz.
    pub async fn get_vfo(&self) -> Result<u64, RigError> {
        self.get_vfo_typed().await
    }

    /// Alias dla `get_vfo`.
    pub async fn get_frequency(&self) -> Result<u64, RigError> {
        self.get_vfo().await
    }

    pub async fn set_vfo(&self, hz: u64) -> Result<(), RigError> {
        self.set_vfo_typed(hz).await
    }

    pub async fn get_mode(&self) -> Result<String, RigError> {
        self.get_mode_typed().await
    }

    pub async fn set_mode(&self, mode: &str) -> Result<(), RigError> {
        self.set_mode_typed(mode).await
    }

    pub async fn get_ptt(&self) -> Result<bool, RigError> {
        self.get_ptt_typed().await
    }

    pub async fn set_ptt(&self, ptt: bool) -> Result<(), RigError> {
        self.set_ptt_typed(ptt).await
    }

    pub async fn get_smeter(&self) -> Result<f64, RigError> {
        self.get_smeter_typed().await.map(|v| v as f64)
    }
}

/// Przelicza odczyt `rig.get_smeter` FLRig (skala 0..100: 0..50 = S0..S9,
/// 50..100 = S9+0..S9+60 dB) na dB względem S9.
pub fn flrig_smeter_db_over_s9(raw: f32) -> f32 {
    let raw = raw.clamp(0.0, 100.0);
    if raw <= 50.0 {
        // 6 dB na stopień S, S0 = -54 dB względem S9.
        raw / 50.0 * 54.0 - 54.0
    } else {
        (raw - 50.0) / 50.0 * 60.0
    }
}

/// Poziom sygnału (dBm) i opis S-unit z odczytu `rig.get_smeter`.
fn flrig_smeter_reading(raw: f32) -> (f32, String) {
    let db_over_s9 = flrig_smeter_db_over_s9(raw);
    (
        HamlibClient::strength_to_dbm(db_over_s9),
        HamlibClient::raw_str_to_s_unit(db_over_s9),
    )
}

/// Implementacja wspólnego interfejsu [`crate::cat::backend::CatBackend`]
/// dla klienta FLRig (XML-RPC).
impl crate::cat::backend::CatBackend for FlrigClient {
    fn kind(&self) -> crate::cat::backend::CatBackendKind {
        crate::cat::backend::CatBackendKind::Flrig
    }

    async fn connect(&mut self) -> Result<(), RigError> {
        // Weryfikacja łączności przez odczyt aktywnego VFO.
        self.get_vfo().await.map(|_| ())
    }

    async fn poll_state(&mut self) -> Result<crate::cat::hamlib::RigState, RigError> {
        let freq = self.get_vfo().await?;
        let mode = self.get_mode().await?;
        let smeter = self.get_smeter().await.unwrap_or(0.0) as f32;
        let (s_meter_dbm, s_meter_unit) = flrig_smeter_reading(smeter);
        let ptt = self.get_ptt().await?;
        Ok(crate::cat::hamlib::RigState {
            frequency_hz: freq,
            mode,
            s_meter_dbm,
            s_meter_unit,
            ptt,
            connected: true,
            ..Default::default()
        })
    }

    async fn set_frequency(&self, freq_hz: u64) -> Result<(), RigError> {
        FlrigClient::set_vfo(self, freq_hz).await
    }

    async fn set_mode(&self, mode: &str, _passband_hz: u32) -> Result<(), RigError> {
        FlrigClient::set_mode(self, mode).await
    }

    async fn set_ptt(&self, ptt: bool) -> Result<(), RigError> {
        FlrigClient::set_ptt(self, ptt).await
    }
}

/// Ile razy i co ile sprawdzać, czy FLRig wykonał polecenie z kolejki.
const QUEUE_TRIES: u32 = 6;
const QUEUE_PAUSE: Duration = Duration::from_millis(60);

/// Wartość, której FLRig może nie znać dla danego radia: odmowa to `None`, a zerwane łącze i brak
/// odpowiedzi zostają błędem.
fn answered<T>(reading: Result<T, RigError>) -> Result<Option<T>, RigError> {
    match reading {
        Ok(value) => Ok(Some(value)),
        Err(RigError::Protocol { .. } | RigError::Rejected { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Backend protokołu FLRig oparty o XML-RPC (HTTP).
pub struct FlrigBackend {
    client: FlrigClient,
    connected: bool,
    /// Wynik ostatniego pełnego odczytu; krótki odczyt PTT zmienia w nim samo PTT.
    last_state: Option<RigState>,
}

impl FlrigBackend {
    /// Tworzy nowy backend FLRig dla wskazanego hosta i portu.
    ///
    /// Konstruktor nie wykonuje operacji wejścia/wyjścia. Połączenie weryfikowane
    /// jest asynchronicznie przez [`RigBackend::connect`].
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            client: FlrigClient::new(host, port),
            connected: false,
            last_state: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(host: impl Into<String>, port: u16, timeout: Duration) -> Self {
        Self {
            client: FlrigClient::with_timeout(host, port, timeout),
            connected: false,
            last_state: None,
        }
    }

    /// Sprawdza, czy backend jest logicznie połączony.
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    async fn connect_internal(&mut self) -> Result<(), RigError> {
        self.connected = false;
        // Weryfikacja łączności przez odczyt aktywnego VFO (lekkie zapytanie probe).
        self.client.get_vfo_typed().await?;
        self.connected = true;
        Ok(())
    }

    fn disconnect_internal(&mut self) {
        self.connected = false;
    }

    async fn poll_internal(&mut self) -> Result<RigState, RigError> {
        if !self.connected {
            return Err(RigError::NotConnected);
        }

        let freq = self.client.get_vfo_typed().await?;
        let mode = self.client.get_mode_typed().await?;
        let smeter = self.client.get_smeter_typed().await?;
        let (s_meter_dbm, s_meter_unit) = flrig_smeter_reading(smeter);
        let ptt = self.client.get_ptt_typed().await?;

        let mut state = RigState {
            frequency_hz: freq,
            mode,
            s_meter_dbm,
            s_meter_unit,
            ptt,
            connected: true,
            ..Default::default()
        };
        self.read_vfo_and_split(&mut state).await?;
        self.last_state = Some(state.clone());
        Ok(state)
    }

    /// VFO w użyciu i split. Radio, którego sterownik w FLRig ich nie podaje, zostaje z nieznanym
    /// splitem; zerwane łącze jest błędem odczytu.
    async fn read_vfo_and_split(&self, state: &mut RigState) -> Result<(), RigError> {
        if let Some(on_b) = answered(self.client.get_on_vfo_b_typed().await)? {
            state.note_vfo(on_b);
        }
        let Some(split) = answered(self.client.get_split_typed().await)? else {
            return Ok(());
        };
        state.note_split(split);
        if split {
            let transmit = if state.on_vfo_b() {
                self.client.get_vfo_a_typed().await
            } else {
                self.client.get_vfo_b_typed().await
            };
            state.tx_frequency_hz = answered(transmit)?.filter(|hz| *hz > 0);
        }
        Ok(())
    }

    async fn receiving_on_b(&self) -> Result<bool, RigError> {
        answered(self.client.get_on_vfo_b_typed().await)?.ok_or_else(crate::cat::rig::unknown_vfo)
    }

    /// Emisja VFO nadawczego taka jak odbiorczego (`v1.6.0` 7A). `rig.set_modeA` w części wydań
    /// FLRig zmienia VFO B, więc dla VFO A program przechodzi na nie na chwilę.
    async fn set_transmit_mode(&self, mode: &str) -> Result<(), RigError> {
        if !self.receiving_on_b().await? {
            self.client.set_mode_b_typed(mode).await?;
            return self
                .wait_for(|| self.client.get_mode_b_typed(), |read| read == mode)
                .await;
        }
        self.select_vfo(false).await?;
        let set = self.set_current_mode(mode).await;
        self.select_vfo(true).await?;
        set
    }

    async fn select_vfo(&self, vfo_b: bool) -> Result<(), RigError> {
        self.client
            .set_vfo_str_typed(if vfo_b { "B" } else { "A" })
            .await?;
        self.wait_for(|| self.client.get_on_vfo_b_typed(), |on_b| *on_b == vfo_b)
            .await
    }

    async fn set_split(&self, enabled: bool) -> Result<(), RigError> {
        if enabled {
            let mode = self.client.get_mode_typed().await?;
            self.set_transmit_mode(&mode).await?;
        }
        self.client.set_split_typed(enabled).await?;
        self.wait_for(|| self.client.get_split_typed(), |split| *split == enabled)
            .await
    }

    async fn set_mode(&self, mode: &str) -> Result<(), RigError> {
        let split = answered(self.client.get_split_typed().await)?.unwrap_or(false);
        if split {
            self.set_transmit_mode(mode).await?;
        }
        self.set_current_mode(mode).await
    }

    /// Emisji, której radio nie ma na liście, FLRig nie ustawia i nie zgłasza błędu.
    async fn set_current_mode(&self, mode: &str) -> Result<(), RigError> {
        self.client.set_mode_typed(mode).await?;
        self.wait_for(|| self.client.get_mode_typed(), |read| read == mode)
            .await
    }

    /// FLRig wykonuje polecenia z kolejki, więc skutek widać dopiero w następnym odczycie.
    async fn wait_for<T, F>(
        &self,
        mut read: impl FnMut() -> F,
        holds: impl Fn(&T) -> bool,
    ) -> Result<(), RigError>
    where
        F: std::future::Future<Output = Result<T, RigError>>,
    {
        for attempt in 0..QUEUE_TRIES {
            if attempt > 0 {
                tokio::time::sleep(QUEUE_PAUSE).await;
            }
            if holds(&read().await?) {
                return Ok(());
            }
        }
        Err(RigError::Protocol {
            detail: "FLRig did not report the requested setting".to_string(),
        })
    }

    /// Samo `rig.get_ptt`; bez wcześniejszego pełnego odczytu czyta wszystko.
    async fn verify_ptt_internal(&mut self) -> Result<RigState, RigError> {
        if !self.connected {
            return Err(RigError::NotConnected);
        }
        let Some(mut state) = self.last_state.clone() else {
            return self.poll_internal().await;
        };
        state.ptt = self.client.get_ptt_typed().await?;
        self.last_state = Some(state.clone());
        Ok(state)
    }

    async fn execute_cmd(&mut self, command: &RigCommand) -> Result<(), RigError> {
        if !self.connected {
            return Err(RigError::NotConnected);
        }

        match command {
            RigCommand::ShowSpot(_) | RigCommand::ClearSpots => Err(RigError::Unsupported {
                backend: CatBackendKind::Flrig,
                command: "ShowSpot",
            }),
            RigCommand::SendCw(_) | RigCommand::StopCw | RigCommand::SetCwSpeed(_) => {
                Err(RigError::Unsupported {
                    backend: CatBackendKind::Flrig,
                    command: "SendCw",
                })
            }
            RigCommand::SetFrequency(hz) => self.client.set_vfo_typed(*hz).await,
            RigCommand::SetMode { mode, .. } => self.set_mode(mode).await,
            RigCommand::SetPtt(ptt) => self.client.set_ptt_typed(*ptt).await,
            RigCommand::SetSplitFrequency(hz) => {
                if self.receiving_on_b().await? {
                    self.client.set_vfo_a_typed(*hz).await
                } else {
                    self.client.set_vfo_b_typed(*hz).await
                }
            }
            RigCommand::SwapVfo => Err(RigError::Unsupported {
                backend: CatBackendKind::Flrig,
                command: "SwapVfo",
            }),
            RigCommand::SetPassband(_) => Err(RigError::Unsupported {
                backend: CatBackendKind::Flrig,
                command: "SetPassband",
            }),
            RigCommand::SetSplit { enabled, .. } => self.set_split(*enabled).await,
            RigCommand::SetVfo(vfo) => match crate::cat::rig::vfo_choice(vfo) {
                Some(vfo_b) => self.select_vfo(vfo_b).await,
                None => Err(RigError::Unsupported {
                    backend: CatBackendKind::Flrig,
                    command: "SetVfo",
                }),
            },
            RigCommand::SetRit(_) => Err(RigError::Unsupported {
                backend: CatBackendKind::Flrig,
                command: "SetRit",
            }),
            RigCommand::SetXit(_) => Err(RigError::Unsupported {
                backend: CatBackendKind::Flrig,
                command: "SetXit",
            }),
            RigCommand::SetPower(watts) => self.client.set_power_typed(*watts).await,
        }
    }
}

impl RigBackend for FlrigBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        self.client.frame_tap = Some(tap.with_encoding(FrameEncoding::Text));
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Flrig
    }

    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities {
            frequency: true,
            mode: true,
            passband: false,
            split: true,
            split_frequency: true,
            ptt: true,
            vfo: true,
            vfo_button: crate::cat::rig::VfoButton::Select,
            rit: false,
            xit: false,
            power: true,
            s_meter: true,
            spots: false,
        }
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(self.connect_internal())
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(self.poll_internal())
    }

    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(self.verify_ptt_internal())
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(self.execute_cmd(command))
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        let was_connected = self.connected;
        self.disconnect_internal();
        Box::pin(async move {
            if was_connected {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    self.client.set_ptt_typed(false),
                )
                .await;
            }
            self.client.disconnect().await;
        })
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            let vfo = self.client.get_vfo_typed().await?;
            let mode = self.client.get_mode_typed().await.unwrap_or_default();
            let mut state = RigState::default();
            state.frequency_hz = vfo;
            state.mode = mode;
            state.connected = true;
            state.ptt = false;

            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("FLRIG ({})", self.client.endpoint())),
                model: None,
                firmware: None,
                capabilities: self.capabilities(),
                state: Some(state),
                safe_diagnostic: format!(
                    "Połączenie z FLRIG ({}) powiodło się",
                    self.client.endpoint()
                ),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_xml_handles_special_chars() {
        assert_eq!(escape_xml("a<b>&c\"d'e"), "a&lt;b&gt;&amp;c&quot;d&apos;e");
    }

    #[test]
    fn request_serializes_with_params() {
        let req = XmlRpcRequest::new("rig.set_vfo").param_double(14_074_000.0);
        let xml = req.to_xml();
        assert!(xml.contains("<methodName>rig.set_vfo</methodName>"));
        assert!(xml.contains("<double>14074000</double>"));
        assert!(xml.starts_with("<?xml"));
        assert!(xml.ends_with("</methodCall>"));
    }

    #[test]
    fn request_serializes_empty_params() {
        let xml = XmlRpcRequest::new("rig.get_mode").to_xml();
        assert!(!xml.contains("<params>"));
    }

    #[test]
    fn string_params_are_escaped() {
        let xml = XmlRpcRequest::new("rig.set_mode")
            .param_str("USB<test>")
            .to_xml();
        assert!(xml.contains("USB&lt;test&gt;"));
    }

    #[test]
    fn parse_int_response() {
        let xml = "<?xml version=\"1.0\"?><methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
        assert_eq!(parse_response(xml).unwrap(), XmlRpcValue::Int(14_074_000));
    }

    #[test]
    fn parse_double_response() {
        let xml = "<?xml version=\"1.0\"?><methodResponse><params><param><value><double>14.074</double></value></param></params></methodResponse>";
        assert_eq!(parse_response(xml).unwrap(), XmlRpcValue::Double(14.074));
    }

    #[test]
    fn parse_string_response() {
        let xml = "<?xml version=\"1.0\"?><methodResponse><params><param><value><string>USB</string></value></param></params></methodResponse>";
        assert_eq!(
            parse_response(xml).unwrap(),
            XmlRpcValue::Str("USB".to_string())
        );
    }

    #[test]
    fn parse_bool_response() {
        let xml = "<?xml version=\"1.0\"?><methodResponse><params><param><value><boolean>1</boolean></value></param></params></methodResponse>";
        assert_eq!(parse_response(xml).unwrap(), XmlRpcValue::Bool(true));
    }

    #[test]
    fn parse_fault_response() {
        let xml = "<?xml version=\"1.0\"?><methodResponse><fault><value><struct><member><name>faultCode</name><value><int>4</int></value></member><member><name>faultString</name><value><string>Too many parameters</string></value></member></struct></value></fault></methodResponse>";
        assert!(
            parse_response(xml)
                .unwrap_err()
                .to_string()
                .contains("Too many parameters")
        );
    }

    #[test]
    fn as_int_tolerates_numeric_strings() {
        assert_eq!(
            XmlRpcValue::Str("14074000".to_string()).as_int(),
            Some(14_074_000)
        );
        assert_eq!(XmlRpcValue::Double(7_074_000.0).as_int(), Some(7_074_000));
        assert_eq!(XmlRpcValue::Bool(true).as_int(), Some(1));
    }

    #[test]
    fn as_bool_tolerates_text_variants() {
        assert_eq!(XmlRpcValue::Str("ON".to_string()).as_bool(), Some(true));
        assert_eq!(XmlRpcValue::Int(0).as_bool(), Some(false));
    }

    // ==========================================
    // Atrapa HTTP/XML-RPC dla testów FlrigBackend
    // ==========================================

    async fn run_mock_flrig_server<F, Fut>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
    where
        F: FnOnce(tokio::net::TcpListener) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock listener");
        let port = listener.local_addr().expect("local addr").port();
        let handle = tokio::spawn(handler(listener));
        (port, handle)
    }

    fn xmlrpc_response(xml_body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            xml_body.len(),
            xml_body
        )
    }

    fn ok_int_response(val: i64) -> String {
        xmlrpc_response(&format!(
            "<?xml version=\"1.0\"?><methodResponse><params><param><value><int>{val}</int></value></param></params></methodResponse>"
        ))
    }

    fn ok_double_response(val: f64) -> String {
        xmlrpc_response(&format!(
            "<?xml version=\"1.0\"?><methodResponse><params><param><value><double>{val}</double></value></param></params></methodResponse>"
        ))
    }

    fn ok_str_response(val: &str) -> String {
        xmlrpc_response(&format!(
            "<?xml version=\"1.0\"?><methodResponse><params><param><value><string>{val}</string></value></param></params></methodResponse>"
        ))
    }

    /// Dokumentowana odpowiedź `nil` metody o sygnaturze `n:i` (`rig.set_ptt`): FLRig 2.0.00
    /// `XmlRpcServer::generateResponse(resultValue.toXml())` nie emituje wtedy elementu `<value>`.
    fn nil_response() -> String {
        xmlrpc_response(
            "<?xml version=\"1.0\"?><methodResponse><params><param></param></params></methodResponse>",
        )
    }

    fn fault_response(code: i32, msg: &str) -> String {
        xmlrpc_response(&format!(
            "<?xml version=\"1.0\"?><methodResponse><fault><value><struct><member><name>faultCode</name><value><int>{code}</int></value></member><member><name>faultString</name><value><string>{msg}</string></value></member></struct></value></fault></methodResponse>"
        ))
    }

    async fn read_xmlrpc_request(stream: &mut TcpStream) -> (String, String) {
        let mut buf = Vec::new();
        let mut temp = [0u8; 1024];
        let mut content_len: Option<usize> = None;
        let mut body_start: Option<usize> = None;

        loop {
            let n = tokio::time::timeout(Duration::from_millis(1500), stream.read(&mut temp))
                .await
                .expect("timeout reading request from stream")
                .expect("read from stream");
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&temp[..n]);

            if body_start.is_none()
                && let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                body_start = Some(idx + 4);
                let headers_str = String::from_utf8_lossy(&buf[..idx]);
                for line in headers_str.lines() {
                    let trimmed = line.trim();
                    if let Some(val) = trimmed.strip_prefix("Content-Length:") {
                        content_len = val.trim().parse::<usize>().ok();
                    } else if let Some(val) = trimmed.strip_prefix("content-length:") {
                        content_len = val.trim().parse::<usize>().ok();
                    }
                }
            }

            if let (Some(start), Some(len)) = (body_start, content_len)
                && buf.len() >= start + len
            {
                break;
            }
        }

        let body = if let Some(start) = body_start {
            String::from_utf8_lossy(&buf[start..]).to_string()
        } else {
            String::from_utf8_lossy(&buf).to_string()
        };

        let method = if let Some(start) = body.find("<methodName>") {
            if let Some(end) = body[start..].find("</methodName>") {
                body[start + 12..start + end].trim().to_string()
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        (method, body)
    }

    /// `R3-LOW-09`: PTT ON ma jedną próbę, więc zerwane łącze podaje swoją przyczynę, a FLRig
    /// dostaje dokładnie jedno polecenie.
    #[tokio::test]
    async fn v160_5b_a_single_attempt_reports_its_own_error() {
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        let (port, server) = run_mock_flrig_server(move |listener| async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                read_xmlrpc_request(&mut stream).await;
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        })
        .await;
        let client = FlrigClient::new("127.0.0.1", port);
        let error = client.set_ptt_typed(true).await.unwrap_err();
        server.abort();
        assert!(matches!(error, RigError::Connect { .. }), "{error:?}");
        let text = format!("{error:?}");
        assert!(!text.contains("retries"), "{text}");
        assert!(!text.contains("no request was sent"), "{text}");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    // ==========================================
    // Testy FlrigBackend (CAT-3)
    // ==========================================

    #[tokio::test]
    async fn flrig_poll_reads_vfo_mode_smeter_ptt() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // 1. connect() probe: rig.get_vfo
            let (mut stream, _) = listener.accept().await.expect("accept 1");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_vfo");
            stream
                .write_all(ok_int_response(14_074_000).as_bytes())
                .await
                .unwrap();

            // 2. poll(): rig.get_vfo
            let (mut stream, _) = listener.accept().await.expect("accept 2");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_vfo");
            stream
                .write_all(ok_int_response(14_074_000).as_bytes())
                .await
                .unwrap();

            // 3. poll(): rig.get_mode
            let (mut stream, _) = listener.accept().await.expect("accept 3");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_mode");
            stream
                .write_all(ok_str_response("USB").as_bytes())
                .await
                .unwrap();

            // 4. poll(): rig.get_smeter
            let (mut stream, _) = listener.accept().await.expect("accept 4");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_smeter");
            stream
                .write_all(ok_double_response(75.0).as_bytes())
                .await
                .unwrap();

            // 5. poll(): rig.get_ptt
            let (mut stream, _) = listener.accept().await.expect("accept 5");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_ptt");
            // Udokumentowana sygnatura `i:n` — odpowiedź jest liczbą całkowitą.
            stream
                .write_all(ok_int_response(1).as_bytes())
                .await
                .unwrap();

            // 6. poll(): VFO w użyciu, split i częstotliwość nadawania
            for (expected, reply) in [
                ("rig.get_AB", ok_str_response("A")),
                ("rig.get_split", ok_int_response(1)),
                ("rig.get_vfoB", ok_int_response(14_079_000)),
            ] {
                let (mut stream, _) = listener.accept().await.expect(expected);
                let (method, _) = read_xmlrpc_request(&mut stream).await;
                assert_eq!(method, expected);
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        })
        .await;

        let mut backend = FlrigBackend::new("127.0.0.1", port);
        assert!(!backend.is_connected());
        backend.connect().await.unwrap();
        assert!(backend.is_connected());

        let state = backend.poll().await.unwrap();
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.mode, "USB");
        // 75 na skali 0..100 FLRig = S9+30 dB = -43 dBm.
        assert_eq!(state.s_meter_dbm, -43.0);
        assert_eq!(state.s_meter_unit, "S9+30dB");
        assert!(state.ptt);
        assert!(state.connected);
        assert_eq!(state.passband_hz, 0, "FLRig was not asked for the filter");
        assert!(state.split_enabled);
        assert_eq!(
            (state.vfo.as_str(), state.tx_vfo.as_str()),
            ("VFOA", "VFOB")
        );
        assert_eq!(state.tx_frequency_hz, Some(14_079_000));

        backend.disconnect().await;
        assert!(!backend.is_connected());
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_execute_supported_commands() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // 1. connect() probe
            let (mut stream, _) = listener.accept().await.expect("accept connect");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_vfo");
            stream
                .write_all(ok_int_response(14_074_000).as_bytes())
                .await
                .unwrap();

            // 2. SetFrequency
            let (mut stream, _) = listener.accept().await.expect("accept set_vfo");
            let (method, body) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.set_vfo");
            assert!(body.contains("7074000"));
            stream
                .write_all(ok_double_response(7_074_000.0).as_bytes())
                .await
                .unwrap();

            // 3. SetMode: bez splitu tylko VFO w użyciu
            let (mut stream, _) = listener.accept().await.expect("accept get_split");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_split");
            stream
                .write_all(ok_int_response(0).as_bytes())
                .await
                .unwrap();
            let (mut stream, _) = listener.accept().await.expect("accept set_mode");
            let (method, body) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.set_mode");
            assert!(body.contains("CW"));
            stream
                .write_all(ok_int_response(1).as_bytes())
                .await
                .unwrap();
            let (mut stream, _) = listener.accept().await.expect("accept get_mode");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_mode");
            stream
                .write_all(ok_str_response("CW").as_bytes())
                .await
                .unwrap();

            // 4. SetPtt(true)
            let (mut stream, _) = listener.accept().await.expect("accept set_ptt true");
            let (method, body) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.set_ptt");
            // Udokumentowana sygnatura `n:i` — parametr jest liczbą całkowitą, wynik jest `nil`.
            assert!(body.contains("<int>1</int>"));
            assert!(!body.contains("<boolean>"));
            stream.write_all(nil_response().as_bytes()).await.unwrap();

            // 5. SetPtt(false)
            let (mut stream, _) = listener.accept().await.expect("accept set_ptt false");
            let (method, body) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.set_ptt");
            assert!(body.contains("<int>0</int>"));
            assert!(!body.contains("<boolean>"));
            stream.write_all(nil_response().as_bytes()).await.unwrap();
        })
        .await;

        let mut backend = FlrigBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();

        backend
            .execute(&RigCommand::SetFrequency(7_074_000))
            .await
            .unwrap();
        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 500,
            })
            .await
            .unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_unsupported_commands() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept connect");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_vfo");
            stream
                .write_all(ok_int_response(14_074_000).as_bytes())
                .await
                .unwrap();
        })
        .await;

        let mut backend = FlrigBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();

        let unsupported = [
            (RigCommand::SetPassband(2400), "SetPassband"),
            (RigCommand::SetRit(100), "SetRit"),
            (RigCommand::SetXit(-50), "SetXit"),
        ];

        for (cmd, name) in unsupported {
            let err = backend.execute(&cmd).await.unwrap_err();
            assert_eq!(
                err,
                RigError::Unsupported {
                    backend: CatBackendKind::Flrig,
                    command: name,
                }
            );
        }

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_fault_response_is_protocol_error() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept connect");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_vfo");
            stream
                .write_all(fault_response(4, "Too many parameters").as_bytes())
                .await
                .unwrap();
        })
        .await;

        let mut backend = FlrigBackend::new("127.0.0.1", port);
        let err = backend.connect().await.unwrap_err();
        assert!(!backend.is_connected());
        match err {
            RigError::Protocol { detail } => {
                assert!(detail.contains("Too many parameters"));
            }
            other => panic!("expected RigError::Protocol, got: {other:?}"),
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_connect_failure_is_typed_error() {
        let mut backend = FlrigBackend::with_timeout("127.0.0.1", 1, Duration::from_millis(50));
        let err = backend.connect().await.unwrap_err();
        assert!(!backend.is_connected());
        assert!(matches!(
            err,
            RigError::Connect { .. } | RigError::Timeout { .. }
        ));
    }

    #[tokio::test]
    async fn flrig_poll_without_connect_is_not_connected() {
        let mut backend = FlrigBackend::new("127.0.0.1", 1234);
        let err = backend.poll().await.unwrap_err();
        assert_eq!(err, RigError::NotConnected);
    }

    #[tokio::test]
    async fn flrig_execute_without_connect_is_not_connected() {
        let mut backend = FlrigBackend::new("127.0.0.1", 1234);
        let err = backend
            .execute(&RigCommand::SetFrequency(14_074_000))
            .await
            .unwrap_err();
        assert_eq!(err, RigError::NotConnected);
    }

    #[tokio::test]
    async fn flrig_disconnect_is_idempotent() {
        let mut backend = FlrigBackend::new("127.0.0.1", 1234);
        backend.disconnect().await;
        backend.disconnect().await;
        backend.disconnect().await;
        assert!(!backend.is_connected());
    }

    #[test]
    fn flrig_kind_and_capabilities() {
        let backend = FlrigBackend::new("127.0.0.1", 1234);
        assert_eq!(backend.kind(), CatBackendKind::Flrig);

        let caps = backend.capabilities();
        let expected = RigCapabilities {
            frequency: true,
            mode: true,
            passband: false,
            split: true,
            split_frequency: true,
            ptt: true,
            vfo: true,
            vfo_button: crate::cat::rig::VfoButton::Select,
            rit: false,
            xit: false,
            power: true,
            s_meter: true,
            spots: false,
        };
        assert_eq!(caps, expected);

        assert!(caps.supports(&RigCommand::SetFrequency(14_000_000)));
        assert!(caps.supports(&RigCommand::SetMode {
            mode: "USB".to_string(),
            passband_hz: 2400,
        }));
        assert!(caps.supports(&RigCommand::SetPtt(true)));
        assert!(caps.supports(&RigCommand::SetSplitFrequency(14_000_000)));
        assert!(caps.supports(&RigCommand::SetSplit {
            enabled: true,
            tx_vfo: "VFOB".to_string(),
        }));
        assert!(caps.supports(&RigCommand::SetVfo("VFOB".to_string())));
        assert!(caps.supports(&RigCommand::SetPower(100.0)));

        assert!(!caps.supports(&RigCommand::SetPassband(2400)));
        assert!(!caps.supports(&RigCommand::SetRit(100)));
        assert!(!caps.supports(&RigCommand::SetXit(100)));
    }

    #[tokio::test]
    async fn flrig_call_timeout_is_typed_timeout() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (_stream, _) = listener.accept().await.expect("accept connect");
            // Do not reply, hold connection until client times out
            tokio::time::sleep(Duration::from_millis(150)).await;
        })
        .await;

        let mut backend = FlrigBackend::with_timeout("127.0.0.1", port, Duration::from_millis(50));
        let err = backend.connect().await.unwrap_err();
        assert!(!backend.is_connected());
        assert!(matches!(err, RigError::Timeout { .. }));

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_backend_reuses_single_tcp_stream_across_multiple_xmlrpc_calls() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // Serwer przyjmuje DOKŁADNIE JEDNO połączenie TCP
            let (mut stream, _) = listener.accept().await.expect("accept single connection");

            // Obsługa żądania 1 (get_vfo)
            let (method1, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method1, "rig.get_vfo");
            let xml1 = "<?xml version=\"1.0\"?><methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml1.len(),
                xml1
            );
            stream.write_all(resp1.as_bytes()).await.unwrap();

            // Obsługa żądania 2 (get_mode) na TYM SAMYM gnieździe
            let (method2, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method2, "rig.get_mode");
            let xml2 = "<?xml version=\"1.0\"?><methodResponse><params><param><value><string>CW</string></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);

        let mode = client.get_mode_typed().await.unwrap();
        assert_eq!(mode, "CW");

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_execute_split_vfo_power_supported() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");

            // 1. connect() probe: rig.get_vfo
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_vfo");
            stream
                .write_all(ok_int_response(14_074_000).as_bytes())
                .await
                .unwrap();

            // 2. SetSplitFrequency: odbiór na A, więc rig.set_vfoB
            let (mut stream, _) = listener.accept().await.expect("accept get_AB");
            let (method, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.get_AB");
            stream
                .write_all(ok_str_response("A").as_bytes())
                .await
                .unwrap();
            let (mut stream, _) = listener.accept().await.expect("accept 2");
            let (method, body) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.set_vfoB");
            assert!(body.contains("7074000"));
            stream
                .write_all(ok_double_response(7_074_000.0).as_bytes())
                .await
                .unwrap();

            // 3. SetSplit: emisja VFO B jak na A, potem rig.set_split
            for (expected, parameter, reply) in [
                ("rig.get_mode", "", ok_str_response("CW")),
                ("rig.get_AB", "", ok_str_response("A")),
                ("rig.set_modeB", "CW", nil_response()),
                ("rig.get_modeB", "", ok_str_response("CW")),
                ("rig.set_split", "<int>1</int>", nil_response()),
                ("rig.get_split", "", ok_int_response(1)),
            ] {
                let (mut stream, _) = listener.accept().await.expect(expected);
                let (method, body) = read_xmlrpc_request(&mut stream).await;
                assert_eq!(method, expected);
                assert!(body.contains(parameter), "{expected}: {body}");
                stream.write_all(reply.as_bytes()).await.unwrap();
            }

            // 4. SetPower -> rig.set_power
            let (mut stream, _) = listener.accept().await.expect("accept 4");
            let (method, body) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method, "rig.set_power");
            assert!(body.contains("<int>100</int>"));
            assert!(!body.contains("<double>"));
            stream.write_all(nil_response().as_bytes()).await.unwrap();
        })
        .await;

        let mut backend = FlrigBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        backend
            .execute(&RigCommand::SetSplitFrequency(7_074_000))
            .await
            .unwrap();
        backend
            .execute(&RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            })
            .await
            .unwrap();
        backend.execute(&RigCommand::SetPower(100.0)).await.unwrap();
        backend.disconnect().await;
        server_task.await.unwrap();
    }

    // ==========================================
    // Testy Framingu HTTP/1.1 Keep-Alive FLRig (CAT-017 KROK 3)
    // ==========================================

    #[tokio::test]
    async fn flrig_keep_alive_parses_two_sequential_responses() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");

            let (method1, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method1, "rig.get_vfo");
            let xml1 = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml1.len(),
                xml1
            );
            stream.write_all(resp1.as_bytes()).await.unwrap();

            let (method2, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method2, "rig.get_mode");
            let xml2 = "<methodResponse><params><param><value><string>USB</string></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);

        let mode = client.get_mode_typed().await.unwrap();
        assert_eq!(mode, "USB");
        assert!(client.is_connected().await);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_keep_alive_preserves_buffered_second_response() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");

            let (method1, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method1, "rig.get_vfo");

            let xml1 = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml1.len(),
                xml1
            );

            let xml2 = "<methodResponse><params><param><value><string>CW</string></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );

            // Wysylamy obie odpowiedzi w jednym strumieniu
            let combined = format!("{resp1}{resp2}");
            stream.write_all(combined.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);

        // Druga odpowiedz zostala zachowana w trwalym buforze odbiorczym klienta
        let mode = client.get_mode_typed().await.unwrap();
        assert_eq!(mode, "CW");

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_partial_header_is_reassembled() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            let xml = "<methodResponse><params><param><value><int>7000000</int></value></param></params></methodResponse>";
            let part1 = "HTTP/1.1 200 OK\r\n";
            let part2 = format!("Content-Length: {}\r\n", xml.len());
            let part3 = format!("Connection: keep-alive\r\n\r\n{xml}");

            stream.write_all(part1.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(15)).await;
            stream.write_all(part2.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(15)).await;
            stream.write_all(part3.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 7_000_000);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_partial_body_is_reassembled() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            let xml = "<methodResponse><params><param><value><string>RTTY</string></value></param></params></methodResponse>";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                xml.len()
            );

            let body_part1 = &xml[..20];
            let body_part2 = &xml[20..];

            let first_chunk = format!("{header}{body_part1}");
            stream.write_all(first_chunk.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            stream.write_all(body_part2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let mode = client.get_mode_typed().await.unwrap();
        assert_eq!(mode, "RTTY");

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_content_length_limits_single_response_body() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            let xml = "<methodResponse><params><param><value><int>14200000</int></value></param></params></methodResponse>";
            let trailing = "EXTRA_TRAILING_BYTES_NOT_PART_OF_BODY";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}{}",
                xml.len(),
                xml,
                trailing
            );

            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_200_000);
        // Nadmiarowe bajty pozostaja w buforze odbiorczym
        assert_eq!(client.buffer_len().await, 37);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_peer_close_before_header_is_error() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream).await;
            drop(stream); // zamkniecie przed naglowkiem

            if let Ok((mut stream2, _)) = listener.accept().await {
                let _ = read_xmlrpc_request(&mut stream2).await;
                drop(stream2); // proba 2 rowniez zamknieta
            }
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(
            err,
            RigError::Connect { .. } | RigError::Protocol { .. }
        ));

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_peer_close_mid_body_is_error() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            let xml_part = "<methodResponse><params>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: keep-alive\r\n\r\n{xml_part}"
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
            drop(stream); // zamkniecie w trakcie czytania body
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(err, RigError::Protocol { .. }));
        if let RigError::Protocol { detail } = err {
            assert!(detail.contains("truncated") || detail.contains("peer closed"));
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_peer_close_after_complete_response_reconnects_cleanly() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // Pierwsze zadanie: kompletna odpowiedz z Connection: close
            let (mut stream1, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream1).await;
            let xml1 = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                xml1.len(),
                xml1
            );
            stream1.write_all(resp1.as_bytes()).await.unwrap();
            drop(stream1);

            // Drugie zadanie: czysty reconnect na nowym polaczeniu
            let (mut stream2, _) = listener.accept().await.expect("accept 2");
            let _ = read_xmlrpc_request(&mut stream2).await;
            let xml2 = "<methodResponse><params><param><value><string>CW</string></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream2.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);

        let mode = client.get_mode_typed().await.unwrap();
        assert_eq!(mode, "CW");

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_malformed_content_length_is_rejected() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: invalid-number\r\n\r\n<body/>";
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(err, RigError::Protocol { .. }));
        if let RigError::Protocol { detail } = err {
            assert!(detail.contains("malformed Content-Length"));
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_duplicate_conflicting_content_length_is_rejected() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 50\r\nContent-Length: 60\r\n\r\n<body/>";
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(err, RigError::Protocol { .. }));
        if let RigError::Protocol { detail } = err {
            assert!(detail.contains("conflicting duplicate Content-Length"));
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_first_xml_error_does_not_mix_with_next_response() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // Zadanie 1: odsyla nieprawidlowy XML
            let (mut stream1, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream1).await;
            let invalid_xml = "NOT_VALID_XML<><>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                invalid_xml.len(),
                invalid_xml
            );
            stream1.write_all(resp1.as_bytes()).await.unwrap();

            // Zadanie 2: przyjmuje nowe polaczenie (gdyz poprzednie zostalo uniewaznione po bledzie protokolu)
            let (mut stream2, _) = listener.accept().await.expect("accept 2");
            let _ = read_xmlrpc_request(&mut stream2).await;
            let valid_xml = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                valid_xml.len(),
                valid_xml
            );
            stream2.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err1 = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(err1, RigError::Protocol { .. }));

        // Po uniewaznieniu skazonego polaczenia, drugie zadanie konczy sie sukcesem
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_response_for_request_one_is_not_used_for_request_two() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");

            let (method1, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method1, "rig.get_vfo");
            let xml1 = "<methodResponse><params><param><value><int>21074000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml1.len(),
                xml1
            );
            stream.write_all(resp1.as_bytes()).await.unwrap();

            let (method2, _) = read_xmlrpc_request(&mut stream).await;
            assert_eq!(method2, "rig.get_mode");
            let xml2 = "<methodResponse><params><param><value><string>FM</string></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let vfo = client.get_vfo_typed().await.unwrap();
        assert_eq!(vfo, 21_074_000);

        let mode = client.get_mode_typed().await.unwrap();
        assert_eq!(mode, "FM");
        assert_ne!(mode, "21074000");

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_reconnect_clears_old_receive_buffer() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // Pierwsze polaczenie: odpowiedz z nadmiarowymi danymi
            let (mut stream1, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream1).await;
            let xml1 = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let trailing = "BUFFERED_LEFTOVER_BYTES";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}{}",
                xml1.len(),
                xml1,
                trailing
            );
            stream1.write_all(resp1.as_bytes()).await.unwrap();

            // Drugie polaczenie po reconnect
            let (mut stream2, _) = listener.accept().await.expect("accept 2");
            let _ = read_xmlrpc_request(&mut stream2).await;
            let xml2 = "<methodResponse><params><param><value><int>7000000</int></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream2.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq1 = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq1, 14_074_000);
        assert_eq!(client.buffer_len().await, 23); // pozostalosci w buforze

        // Jawny disconnect zeruje caly bufor
        client.disconnect().await;
        assert_eq!(client.buffer_len().await, 0);

        // Kolejne wywolanie laczy sie na nowo z czystym buforem
        let freq2 = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq2, 7_000_000);
        assert_eq!(client.buffer_len().await, 0);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_oversized_header_is_rejected() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;
            let padding = "X".repeat(MAX_FLRIG_HTTP_HEADER_BYTES + 100);
            let resp = format!("HTTP/1.1 200 OK\r\nX-Padding: {padding}\r\n\r\n<body/>");
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(err, RigError::Protocol { .. }));
        if let RigError::Protocol { detail } = err {
            assert!(detail.contains("exceeded maximum length"));
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_oversized_body_is_rejected() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n<body/>",
                MAX_FLRIG_XMLRPC_BODY_BYTES + 500
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client.get_vfo_typed().await.unwrap_err();
        assert!(matches!(err, RigError::Protocol { .. }));
        if let RigError::Protocol { detail } = err {
            assert!(detail.contains("exceeds limit"));
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_exact_header_limit_is_accepted() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            let xml = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let base_headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n",
                xml.len()
            );
            let prefix = "X-Pad: ";
            let suffix = "\r\n";
            let fixed_len = base_headers.len() + prefix.len() + suffix.len();
            assert!(fixed_len < MAX_FLRIG_HTTP_HEADER_BYTES);
            let pad_len = MAX_FLRIG_HTTP_HEADER_BYTES - fixed_len;
            let padding = "A".repeat(pad_len);
            let exact_header = format!("{base_headers}{prefix}{padding}{suffix}");
            assert_eq!(exact_header.len(), MAX_FLRIG_HTTP_HEADER_BYTES);

            let resp = format!("{exact_header}\r\n{xml}");
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_exact_body_limit_is_accepted() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            // Tworzymy prawidlowy XML-RPC o lacznej dlugosci MAX_FLRIG_XMLRPC_BODY_BYTES (65536)
            let prefix = "<methodResponse><params><param><value><string>";
            let suffix = "</string></value></param></params></methodResponse>";
            let content_len = MAX_FLRIG_XMLRPC_BODY_BYTES - prefix.len() - suffix.len();
            let pad_str = "K".repeat(content_len);
            let xml = format!("{prefix}{pad_str}{suffix}");
            assert_eq!(xml.len(), MAX_FLRIG_XMLRPC_BODY_BYTES);

            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml.len(),
                xml
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let res = client
            .call(&XmlRpcRequest::new("rig.get_mode"))
            .await
            .unwrap();
        assert!(matches!(res, XmlRpcValue::Str(_)));

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_body_limit_plus_one_is_rejected() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;

            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n<body/>",
                MAX_FLRIG_XMLRPC_BODY_BYTES + 1
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let err = client
            .call(&XmlRpcRequest::new("rig.get_mode"))
            .await
            .unwrap_err();
        assert!(matches!(err, RigError::Protocol { .. }));
        if let RigError::Protocol { detail } = err {
            assert!(detail.contains("exceeds limit"));
        }

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_old_transport_response_is_ignored_after_reconnect() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            // Polaczenie 1: akceptacja i opoznienie
            let (mut stream1, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream1).await;
            tokio::time::sleep(Duration::from_millis(60)).await;

            // Polaczenie 2: akceptacja i natychmiastowa odpowiedz
            let (mut stream2, _) = listener.accept().await.expect("accept 2");
            let _ = read_xmlrpc_request(&mut stream2).await;
            let xml2 = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream2.write_all(resp2.as_bytes()).await.unwrap();

            // Teraz wysylamy odpowiedz na stream 1 (powinna zostac zignorowana)
            let xml1 = "<methodResponse><params><param><value><int>3500000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml1.len(),
                xml1
            );
            let _ = stream1.write_all(resp1.as_bytes()).await;
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        // Pierwsze wywolanie ma lokalny deadline i zostaje przerwane zanim serwer odpowie
        let _ = tokio::time::timeout(Duration::from_millis(30), client.get_vfo_typed()).await;
        let gen1 = client.transport_generation().await;

        // Disconnect wymusza nowa generacje transportu
        client.disconnect().await;

        // Drugie wywolanie laczy sie na stream 2 z pelnym timeoutem klienta
        let freq = client.get_vfo_typed().await.unwrap();
        let gen2 = client.transport_generation().await;
        assert_eq!(freq, 14_074_000);
        assert!(gen2 > gen1);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_transport_reconnect_does_not_publish_old_body() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream1, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream1).await;
            let xml1 = "<methodResponse><params><param><value><string>OLD_BODY</string></value></param></params></methodResponse>";
            let extra = "EXTRA_DATA";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}{}",
                xml1.len(),
                xml1,
                extra
            );
            stream1.write_all(resp1.as_bytes()).await.unwrap();

            let (mut stream2, _) = listener.accept().await.expect("accept 2");
            let _ = read_xmlrpc_request(&mut stream2).await;
            let xml2 = "<methodResponse><params><param><value><string>NEW_BODY</string></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream2.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let mode1 = client.get_mode_typed().await.unwrap();
        assert_eq!(mode1, "OLD_BODY");
        assert_eq!(client.buffer_len().await, 10);

        // Reconnect czysci calkowicie stary bufor
        client.disconnect().await;
        assert_eq!(client.buffer_len().await, 0);

        let mode2 = client.get_mode_typed().await.unwrap();
        assert_eq!(mode2, "NEW_BODY");
        assert_ne!(mode2, "OLD_BODY");

        client.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_new_transport_starts_with_empty_response_buffer() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_xmlrpc_request(&mut stream).await;
            let xml = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml.len(),
                xml
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        assert_eq!(client.buffer_len().await, 0);

        let freq = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq, 14_074_000);
        assert_eq!(client.buffer_len().await, 0);

        client.disconnect().await;
        assert_eq!(client.buffer_len().await, 0);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn flrig_old_transport_close_does_not_close_new_transport() {
        let (port, server_task) = run_mock_flrig_server(|listener| async move {
            let (mut stream1, _) = listener.accept().await.expect("accept 1");
            let _ = read_xmlrpc_request(&mut stream1).await;
            let xml1 = "<methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml1.len(),
                xml1
            );
            stream1.write_all(resp1.as_bytes()).await.unwrap();

            let (mut stream2, _) = listener.accept().await.expect("accept 2");
            let _ = read_xmlrpc_request(&mut stream2).await;

            // Zamkniecie pierwszego polaczenia
            drop(stream1);

            let xml2 = "<methodResponse><params><param><value><int>7000000</int></value></param></params></methodResponse>";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                xml2.len(),
                xml2
            );
            stream2.write_all(resp2.as_bytes()).await.unwrap();
        })
        .await;

        let client = FlrigClient::new("127.0.0.1", port);
        let freq1 = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq1, 14_074_000);

        // Rozlaczenie i nowy transport
        client.disconnect().await;

        let freq2 = client.get_vfo_typed().await.unwrap();
        assert_eq!(freq2, 7_000_000);
        assert!(client.is_connected().await);

        client.disconnect().await;
        server_task.await.unwrap();
    }

    /// Stress CAT-019: 1000 timeoutów i 1000 zerwanych połączeń przez klienta o krótkim limicie
    /// czasu. Każda próba kończy się błędem — nigdy fałszywym sukcesem PTT.
    #[tokio::test]
    async fn cat019_stress_timeout_and_disconnect_1000_each() {
        // 1. Serwer przyjmuje połączenie i nigdy nie odpowiada (timeout klienta).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind silent listener");
        let port = listener.local_addr().expect("local addr").port();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = stream.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                    }
                });
            }
        });

        let client = FlrigClient::with_timeout("127.0.0.1", port, Duration::from_millis(5));
        for iteration in 0..1000 {
            let outcome = client.set_ptt(true).await;
            assert!(
                outcome.is_err(),
                "timeout iteration {iteration}: {outcome:?}"
            );
        }
        client.disconnect().await;
        server.abort();

        // 2. Serwer zamyka połączenie bez odpowiedzi (disconnect podczas odczytu).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind closing listener");
        let port = listener.local_addr().expect("local addr").port();
        let server = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                drop(stream);
            }
        });

        let client = FlrigClient::with_timeout("127.0.0.1", port, Duration::from_millis(50));
        for iteration in 0..1000 {
            let outcome = client.set_ptt(true).await;
            assert!(
                outcome.is_err(),
                "disconnect iteration {iteration}: {outcome:?}"
            );
        }
        client.disconnect().await;
        server.abort();
    }

    #[test]
    fn flrig_smeter_scale_maps_to_s_units_and_db_over_s9() {
        assert_eq!(flrig_smeter_db_over_s9(0.0), -54.0);
        assert_eq!(flrig_smeter_db_over_s9(50.0), 0.0);
        assert_eq!(flrig_smeter_db_over_s9(75.0), 30.0);
        assert_eq!(flrig_smeter_db_over_s9(100.0), 60.0);
        assert_eq!(flrig_smeter_db_over_s9(150.0), 60.0);
        assert_eq!(flrig_smeter_reading(50.0), (-73.0, "S9+00dB".to_string()));
        assert_eq!(flrig_smeter_reading(100.0), (-13.0, "S9+60dB".to_string()));
        assert_eq!(flrig_smeter_reading(0.0).1, "S0");
    }

    // ---- `10B.1e`: wymiana przerwana przez wywołującego.

    use crate::cat::test_support::{FlrigLog, slow_flrig_server};

    fn ptt_commands(log: &FlrigLog) -> Vec<(usize, String)> {
        let log = log.lock().unwrap();
        log.iter()
            .filter(|(_, method)| method.starts_with("rig.set_ptt"))
            .cloned()
            .collect()
    }

    fn assert_true_state(state: &RigState, ptt: bool) {
        assert_eq!(
            (state.frequency_hz, state.mode.as_str(), state.ptt),
            (7_030_000, "CW", ptt)
        );
    }

    /// Wolny odczyt S-metra podczas nadawania przekracza limit odczytu po komendzie PTT
    /// (500 ms). Sesja zostaje sprawna, stan jest prawdziwy, a program nie wysyła PTT OFF.
    #[tokio::test]
    async fn d_10e_slow_reading_while_transmitting_never_releases_ptt() {
        use crate::cat::routing::{RigCommandId, RigId, RigTarget};
        use crate::cat::service::{RigService, RigServiceState};
        let (port, log) = slow_flrig_server("rig.get_smeter", Duration::from_millis(700)).await;
        let rig = RigId::new("rig-1").unwrap();
        let (service, handle) = RigService::spawn(
            rig.clone(),
            Box::new(FlrigBackend::new("127.0.0.1", port)),
            Duration::from_millis(100),
        );
        let worker = tokio::spawn(service.run());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while handle.snapshot().state.is_none() {
            assert!(tokio::time::Instant::now() < deadline, "no first reading");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        handle
            .execute(
                RigCommandId::new(1),
                RigTarget::rig_only(rig),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(1500),
            )
            .await
            .unwrap();
        // Dłużej niż opóźniona odpowiedź i pierwsze automatyczne łączenie (500 ms).
        let end = tokio::time::Instant::now() + Duration::from_millis(1800);
        while tokio::time::Instant::now() < end {
            let snapshot = handle.snapshot();
            assert_eq!(
                snapshot.lifecycle,
                RigServiceState::Ready,
                "{:?}",
                snapshot.last_error
            );
            let state = snapshot.state.unwrap();
            assert_eq!((state.frequency_hz, state.mode.as_str()), (7_030_000, "CW"));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_true_state(&handle.snapshot().state.unwrap(), true);
        assert_eq!(ptt_commands(&log), [(1, "rig.set_ptt(1)".to_string())]);
        worker.abort();
    }

    /// Spóźniona odpowiedź na przerwane PTT ON nie potwierdza PTT OFF: polecenie idzie nowym
    /// połączeniem i czeka na własną odpowiedź.
    #[tokio::test]
    async fn d_10e_late_ptt_on_reply_never_confirms_ptt_off() {
        let (port, log) = slow_flrig_server("rig.set_ptt", Duration::from_millis(300)).await;
        let mut backend = FlrigBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let on = RigCommand::SetPtt(true);
        let interrupted = tokio::time::timeout(Duration::from_millis(80), backend.execute(&on));
        assert!(interrupted.await.is_err(), "the caller must give up first");
        assert!(
            !backend.client.is_connected().await,
            "the out-of-step socket is closed"
        );

        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        assert_eq!(
            ptt_commands(&log),
            [
                (1, "rig.set_ptt(1)".to_string()),
                (2, "rig.set_ptt(0)".to_string())
            ]
        );
        for _ in 0..2 {
            assert_true_state(&backend.poll().await.unwrap(), false);
        }
    }

    /// Przerwany odczyt stanu nie przesuwa odpowiedzi następnych zapytań.
    #[tokio::test]
    async fn d_10e_interrupted_poll_does_not_shift_later_replies() {
        for slow in ["rig.get_mode", "rig.get_ptt"] {
            let (port, _log) = slow_flrig_server(slow, Duration::from_millis(250)).await;
            let mut backend = FlrigBackend::new("127.0.0.1", port);
            backend.connect().await.unwrap();
            let interrupted = tokio::time::timeout(Duration::from_millis(80), backend.poll());
            assert!(interrupted.await.is_err(), "{slow}");
            for _ in 0..2 {
                assert_true_state(&backend.poll().await.unwrap(), false);
            }
        }
    }

    /// `10B.1g` (`F-MED-05`): PTT OFF na wygasłym gnieździe keep-alive idzie raz jeszcze nowym
    /// połączeniem; PTT ON nigdy nie jest ponawiane, a świeże połączenie nie daje ponowienia.
    #[tokio::test]
    async fn f_med_05_only_ptt_off_is_repeated_after_a_stale_keep_alive_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = FlrigLog::default();
        let shared = std::sync::Arc::clone(&log);
        tokio::spawn(async move {
            let mut connection = 0;
            while let Ok((mut stream, _)) = listener.accept().await {
                connection += 1;
                let mut buf = vec![0u8; 4096];
                let mut answered = 0;
                while let Ok(n @ 1..) = stream.read(&mut buf).await {
                    let request = String::from_utf8_lossy(&buf[..n]).to_string();
                    let ptt = |v: &str| request.contains(&format!("<int>{v}</int>"));
                    let method = match (request.contains("rig.set_ptt"), ptt("1"), ptt("0")) {
                        (true, true, _) => "rig.set_ptt(1)",
                        (true, _, true) => "rig.set_ptt(0)",
                        _ => "read",
                    };
                    shared
                        .lock()
                        .unwrap()
                        .push((connection, method.to_string()));
                    // FLRig zamyka bezczynne gniazdo: pierwsze polecenie po odczycie przepada.
                    if answered == 1 {
                        break;
                    }
                    answered += 1;
                    let reply = if method == "read" {
                        ok_int_response(7_030_000)
                    } else {
                        nil_response()
                    };
                    let reply = reply.replace("Connection: close", "Connection: keep-alive");
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            }
        });

        for (ptt, expected) in [
            (false, vec![(1, "rig.set_ptt(0)"), (2, "rig.set_ptt(0)")]),
            (true, vec![(3, "rig.set_ptt(1)")]),
        ] {
            log.lock().unwrap().clear();
            let client = FlrigClient::with_timeout("127.0.0.1", port, Duration::from_millis(500));
            client.get_vfo_typed().await.unwrap();
            let result = client.set_ptt_typed(ptt).await;
            assert_eq!(result.is_ok(), !ptt, "{result:?}");
            let expected: Vec<_> = expected
                .iter()
                .map(|(n, m)| (*n, (*m).to_string()))
                .collect();
            assert_eq!(ptt_commands(&log), expected);
        }
    }

    /// `10B.1g` (`F-MED-05`): błąd na nowo otwartym połączeniu nie jest ponawiany.
    #[tokio::test]
    async fn f_med_05_a_fresh_connection_is_tried_once() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = std::sync::Arc::clone(&accepted);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(stream);
            }
        });
        let client = FlrigClient::with_timeout("127.0.0.1", port, Duration::from_millis(200));
        assert!(client.set_ptt_typed(false).await.is_err());
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
