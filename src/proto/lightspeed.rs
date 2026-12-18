// Ported from mautrix-meta's messagix (pkg/messagix/lightspeed and table.SPToDepMap),
// AGPL-3.0-or-later.
//! Lightspeed (LS) step decoder.
//!
//! An LS payload is a small program: nested JSON arrays whose first element is an opcode
//! (`[1, ...]` block, `[5, "insertMessage", arg...]` stored procedure call, `[19, "123"]` int64,
//! `[9]` undefined, `[23, cond, then, else]` if, ...). Only the opcodes Go implements are
//! evaluated; each stored procedure call becomes a row in an [`LsTable`]. See docs/LIGHTSPEED.md.
//!
//! The decoder never panics: malformed steps (wrong types, missing operands) are skipped with a
//! debug log, where the Go code would have panicked or logged a warning.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::proto::table::{LsTable, LsValue, SP_TABLE};

/// Step opcodes (Go `StepType`, lightspeed/lightspeed.go:5). The decoder implements BLOCK, LOAD,
/// STORE, STORE_ARRAY, CALL_STORED_PROCEDURE, UNDEFINED, I64_FROM_STRING, IF, NOT,
/// NATIVE_OP_CURRENT_TIME, CALL_NATIVE_OPERATION, NATIVE_OP_MAP_CREATE, NATIVE_OP_MAP_SET,
/// NATIVE_OP_ARRAY_CREATE, NATIVE_OP_ARRAY_APPEND, NATIVE_OP_ARRAY_GET_SIZE, LOGGER_LOG, I64_ADD,
/// I64_EQUAL and TO_BLOB, like Go; every other opcode evaluates to null.
pub mod step_type {
    pub const BLOCK: i64 = 1;
    pub const LOAD: i64 = 2;
    pub const STORE: i64 = 3;
    pub const STORE_ARRAY: i64 = 4;
    pub const CALL_STORED_PROCEDURE: i64 = 5;
    pub const CALL_NATIVE_TYPE_OPERATION: i64 = 6;
    pub const CALL_NATIVE_OPERATION: i64 = 7;
    pub const LIST: i64 = 8;
    pub const UNDEFINED: i64 = 9;
    pub const INFINITY: i64 = 10;
    pub const NAN: i64 = 11;
    pub const RETURN: i64 = 12;
    pub const BOOL_TO_STR: i64 = 13;
    pub const BLOBS_TO_STRING: i64 = 14;
    pub const BLOBS_OF_STRING: i64 = 15;
    pub const TO_BLOB: i64 = 16;
    pub const I64_OF_FLOAT: i64 = 17;
    pub const I64_TO_FLOAT: i64 = 18;
    pub const I64_FROM_STRING: i64 = 19;
    pub const I64_TO_STRING: i64 = 20;
    pub const READ_GK: i64 = 21;
    pub const READ_QE: i64 = 22;
    pub const IF: i64 = 23;
    pub const OR: i64 = 24;
    pub const AND: i64 = 25;
    pub const NOT: i64 = 26;
    pub const IS_NULL: i64 = 27;
    pub const ENFORCE_NOT_NULL: i64 = 28;
    pub const GENERIC_EQUAL: i64 = 29;
    pub const I64_EQUAL: i64 = 30;
    pub const BLOB_EQUAL: i64 = 31;
    pub const GENERIC_NOT_EQUAL: i64 = 32;
    pub const I64_NOT_EQUAL: i64 = 33;
    pub const BLOB_NOT_EQUAL: i64 = 34;
    pub const GENERIC_GREATER_THAN: i64 = 35;
    pub const I64_GREATER_THAN: i64 = 36;
    pub const BLOB_GREATER_THAN: i64 = 37;
    pub const GENERIC_GREATER_THAN_OR_EQUAL: i64 = 38;
    pub const I64_GREATER_THAN_OR_EQUAL: i64 = 39;
    pub const BLOB_GREATER_THAN_OR_EQUAL: i64 = 40;
    pub const GENERIC_LESS_THAN: i64 = 41;
    pub const I64_LESS_THAN: i64 = 42;
    pub const BLOB_LESS_THAN: i64 = 43;
    pub const GENERIC_LESS_THAN_OR_EQUAL: i64 = 44;
    pub const I64_LESS_THAN_OR_EQUAL: i64 = 45;
    pub const BLOB_LESS_THAN_OR_EQUAL: i64 = 46;
    pub const THROW: i64 = 47;
    pub const LOG_CONSOLE: i64 = 48;
    pub const LOGGER_LOG: i64 = 49;
    pub const NATIVE_OP_ARRAY_CREATE: i64 = 50;
    pub const NATIVE_OP_ARRAY_APPEND: i64 = 51;
    pub const NATIVE_OP_ARRAY_GET_SIZE: i64 = 52;
    pub const NATIVE_OP_MAP_CREATE: i64 = 53;
    pub const NATIVE_OP_MAP_GET: i64 = 54;
    pub const NATIVE_OP_MAP_SET: i64 = 55;
    pub const NATIVE_OP_MAP_KEYS: i64 = 56;
    pub const NATIVE_OP_MAP_DELETE: i64 = 57;
    pub const NATIVE_OP_MAP_HAS: i64 = 58;
    pub const NATIVE_OP_STR_JOIN: i64 = 59;
    pub const NATIVE_OP_CURRENT_TIME: i64 = 60;
    pub const NATIVE_OP_JSON_STRINGIFY: i64 = 61;
    pub const NATIVE_OP_RNG_NUM: i64 = 62;
    pub const NATIVE_OP_LOCALIZATION_SUPPORTED: i64 = 63;
    pub const NATIVE_OP_LOCALIZATION_SUPPORTED_V2: i64 = 64;
    pub const NATIVE_OP_RESOLVE_LOCALIZED: i64 = 65;
    pub const NATIVE_OP_RESOLVE_LOCALIZED_V2: i64 = 66;
    pub const ADD: i64 = 68;
    pub const I64_ADD: i64 = 69;
    pub const I64_CAST: i64 = 70;
    pub const READ_JUSTKNOB: i64 = 71;
    pub const READ_IGGK: i64 = 72;
    pub const GET_RUN_MODE: i64 = 73;
    pub const STR_TRIM: i64 = 74;
    pub const STR_REPLACE: i64 = 75;
    pub const JOIN: i64 = 76;
    pub const STR_LIKE: i64 = 77;
    pub const LENGTH: i64 = 78;
    pub const IN: i64 = 79;
    pub const IN_VEC: i64 = 80;
    pub const SUB: i64 = 81;
    pub const MUL: i64 = 82;
    pub const DIV: i64 = 83;
    pub const MOD: i64 = 84;
    pub const I64_SUB: i64 = 85;
    pub const I64_MUL: i64 = 86;
    pub const I64_DIV: i64 = 87;
    pub const I64_MOD: i64 = 88;
    pub const I64_IN: i64 = 89;
    pub const I64_IN_VEC: i64 = 90;
    pub const BITWISE_LEFT_SHIFT: i64 = 91;
    pub const BITWISE_RIGHT_SHIFT: i64 = 92;
    pub const ARITHMETIC_RIGHT_SHIFT: i64 = 93;
    pub const BITWISE_AND: i64 = 94;
    pub const BITWISE_OR: i64 = 95;
    pub const BITWISE_XOR: i64 = 96;
    pub const TERNARY: i64 = 97;
    pub const XOR: i64 = 98;
    pub const NULLISH_COALESE: i64 = 99;
    pub const READ_COLUMN: i64 = 100;
    pub const READ_COLUMN_REF: i64 = 101;
    pub const READ_GROUP_COUNT: i64 = 102;
    pub const COMMENT: i64 = 103;
    pub const IMPORT: i64 = 104;
    pub const LOOP: i64 = 105;
    pub const QUERY_COMPARISON_EQUAL: i64 = 106;
    pub const QUERY_COMPARISON_NOT_EQUAL: i64 = 107;
    pub const QUERY_COMPARISON_GREATER_THAN: i64 = 108;
    pub const QUERY_COMPARISON_GREATER_THAN_OR_EQUAL: i64 = 109;
    pub const QUERY_COMPARISON_LESS_THAN: i64 = 110;
    pub const QUERY_COMPARISON_LESS_THAN_OR_EQUAL: i64 = 111;
    pub const QUERY_MERGE_CONSTRAINTS: i64 = 112;
    pub const QUERY_FETCH_ROWS: i64 = 113;
    pub const QUERY_FILTER_ROWS: i64 = 114;
    pub const QUERY_SORT_ROWS_BY: i64 = 115;
    pub const QUERY_DELETE_ROWS: i64 = 116;
    pub const QUERY_SLICE_ROWS: i64 = 117;
    pub const QUERY_COUNT_ROWS: i64 = 118;
    pub const QUERY_PEEK_NEXT_ROW_ID: i64 = 119;
    pub const QUERY_UPDATE_ROWS: i64 = 120;
    pub const QUERY_INSERT_ROWS: i64 = 121;
    pub const QUERY_PUT_ROWS: i64 = 122;
    pub const QUERY_FOREACH_ROW: i64 = 123;
    pub const QUERY_SELECT_MATCH_ROW: i64 = 124;
    pub const QUERY_CURSOR_SLICE: i64 = 125;
    pub const QUERY_GROUP_BY: i64 = 126;
}

/// Maximum nesting of step arrays; deeper steps evaluate to null (guards the stack).
/// Real payloads nest far less, and serde_json already refuses JSON nested deeper
/// than 128 when parsing a payload string. Each level costs several stack frames
/// (large in debug builds), so this stays well under what a 2 MB thread stack holds.
const MAX_DEPTH: usize = 100;

/// Stored procedure name -> Go `LSTable` field name (Go `DependencyMap`).
pub type DependencyMap = HashMap<String, String>;

/// Go `Dependency` (lightspeed.go:138): one entry of the `dependencies` list that comes with LS
/// payloads embedded in the messages page or GraphQL responses:
/// `{"name": "insertMessage", "value": {"__dr": "<LSTable field name>"}}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    #[serde(default, deserialize_with = "crate::proto::null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "crate::proto::null_default")]
    pub value: DependencyValue,
}

/// Go `DependencyValue` (lightspeed.go:143).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyValue {
    #[serde(
        rename = "__dr",
        default,
        deserialize_with = "crate::proto::null_default"
    )]
    pub reference_name: String,
}

/// Go `DependencyList.ToMap` (lightspeed.go:150): `name -> value.__dr`.
pub fn dependency_list_to_map(list: &[Dependency]) -> DependencyMap {
    list.iter()
        .map(|d| (d.name.clone(), d.value.reference_name.clone()))
        .collect()
}

/// Go `table.SPToDepMap` (table/table.go:366): map the `sp` list of a publish response to
/// `LSTable` field names through [`SP_TABLE`]. Unknown names are skipped (calls to them end up
/// in [`LsTable::unknown`]).
pub fn sp_to_dep_map(sp: &[String]) -> HashMap<String, String> {
    static SP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let table = SP.get_or_init(|| SP_TABLE.iter().copied().collect());
    let mut m = HashMap::with_capacity(sp.len());
    for d in sp {
        match table.get(d.as_str()) {
            Some(dep) => {
                m.insert(d.clone(), (*dep).to_owned());
            }
            None => tracing::debug!(dependency = %d, "Unknown dependency in sp"),
        }
    }
    m
}

/// Go `LightSpeedData` (lightspeed.go:133): the JSON object in a payload string.
/// The steps are under the key `"step"` (matched case-insensitively, like Go's encoding/json).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightSpeedData {
    pub name: String,
    pub steps: Value,
}

impl LightSpeedData {
    /// Parse an LS payload string (`PublishResponseData.payload`, GraphQL `payload`).
    /// Errors on invalid JSON or a non-object payload, like Go's `json.Unmarshal`.
    /// A `null` payload gives empty data.
    pub fn parse(payload: &str) -> anyhow::Result<Self> {
        let v: Value =
            serde_json::from_str(payload).context("failed to parse lightspeed payload JSON")?;
        let map = match v {
            Value::Null => return Ok(Self::default()),
            Value::Object(map) => map,
            other => bail!(
                "lightspeed payload is not a JSON object (got {})",
                json_kind(&other)
            ),
        };
        let name = match go_json_field(&map, "name") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => bail!(
                "lightspeed payload \"name\" is a {}, not a string",
                json_kind(other)
            ),
        };
        let steps = go_json_field(&map, "step").cloned().unwrap_or(Value::Null);
        Ok(Self { name, steps })
    }
}

/// Go encoding/json key matching: exact name first, else case-insensitive.
fn go_json_field<'a>(map: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).or_else(|| {
        map.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    })
}

fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Decode an LS step program into a new table. `deps` maps stored procedure names to `LSTable`
/// field names ([`sp_to_dep_map`] or [`dependency_list_to_map`]).
pub fn decode_steps(steps: &Value, deps: &HashMap<String, String>) -> LsTable {
    let mut table = LsTable::default();
    decode_steps_into(&mut table, steps, deps);
    table
}

/// Decode an LS step program, appending rows to `table` (Go reuses one table across the
/// several LS payloads embedded in the messages page).
pub fn decode_steps_into(table: &mut LsTable, steps: &Value, deps: &HashMap<String, String>) {
    LightSpeedDecoder::new(deps, table).decode(steps);
}

/// Go `PublishResponseData.Parse` (socket.go:198): parse the `payload` string of a publish
/// response and decode it with the dependencies listed in its `sp`.
pub fn parse_publish_payload(payload: &str, sp: &[String]) -> anyhow::Result<LsTable> {
    let data = LightSpeedData::parse(payload)?;
    let deps = sp_to_dep_map(sp);
    Ok(decode_steps(&data.steps, &deps))
}

/// Go `LightSpeedDecoder` (lightspeed/decode.go:15).
pub struct LightSpeedDecoder<'a> {
    table: &'a mut LsTable,
    dependencies: &'a HashMap<String, String>,
    /// STORE / STORE_ARRAY slots (Go `StatementReferences`).
    statement_references: HashMap<i64, LsValue>,
    depth: usize,
}

impl<'a> LightSpeedDecoder<'a> {
    pub fn new(dependencies: &'a HashMap<String, String>, table: &'a mut LsTable) -> Self {
        LightSpeedDecoder {
            table,
            dependencies,
            statement_references: HashMap::new(),
            depth: 0,
        }
    }

    /// Go `Decode` (decode.go:34): evaluate a step array, or return a plain JSON value as is.
    pub fn decode(&mut self, data: &Value) -> LsValue {
        match data {
            Value::Array(step) => self.decode_step(step),
            other => LsValue::from_json(other),
        }
    }

    fn decode_step(&mut self, s: &[Value]) -> LsValue {
        if self.depth >= MAX_DEPTH {
            tracing::debug!("LS steps nested too deeply, ignoring");
            return LsValue::Null;
        }
        self.depth += 1;
        let ret = self.eval_step(s);
        self.depth -= 1;
        ret
    }

    fn eval_step(&mut self, s: &[Value]) -> LsValue {
        use step_type::*;

        // Go: StepType(int(s[0].(float64))), truncating toward zero.
        let Some(step) = s.first().and_then(Value::as_f64) else {
            tracing::debug!("LS step without a numeric step type");
            return LsValue::Null;
        };
        let step_type = step as i64;
        let step_data = &s[1..];
        match step_type {
            BLOCK => {
                for block in step_data {
                    match block {
                        Value::Array(b) => {
                            self.decode_step(b);
                        }
                        other => tracing::debug!(
                            kind = json_kind(other),
                            "Failed to decode block data (not an array)"
                        ),
                    }
                }
            }
            LOAD => {
                // Go returns int(0) when the key is bad or missing.
                let Some(key) = step_data.first().and_then(Value::as_f64) else {
                    tracing::debug!("[LOAD] failed to get key as a number");
                    return LsValue::Int(0);
                };
                return match self.statement_references.get(&(key as i64)) {
                    Some(v) => v.clone(),
                    None => {
                        tracing::debug!(key, "[LOAD] failed to fetch statement reference for key");
                        LsValue::Int(0)
                    }
                };
            }
            STORE => {
                // Go decodes the value first, then stores it.
                let Some(value) = step_data.get(1) else {
                    tracing::debug!("[STORE] missing value");
                    return LsValue::Null;
                };
                let ret = self.decode(value);
                match step_data.first().and_then(Value::as_f64) {
                    Some(key) => {
                        self.statement_references.insert(key as i64, ret);
                    }
                    None => tracing::debug!("[STORE] key is not a number"),
                }
            }
            STORE_ARRAY => {
                let (Some(key), Some(should_store)) = (
                    step_data.first().and_then(Value::as_f64),
                    step_data.get(1).and_then(Value::as_f64),
                ) else {
                    tracing::debug!("Bad step data in STORE_ARRAY");
                    return LsValue::Null;
                };
                if step_data.len() == 3
                    && let Some(Value::Array(call)) = step_data.get(2)
                    && call.len() == 4
                    && call[0].as_f64() == Some(CALL_STORED_PROCEDURE as f64)
                    && call[1].as_str() == Some("hasPollAttachmentNewerThan")
                {
                    self.statement_references
                        .insert(key as i64, LsValue::I64(0));
                    return LsValue::Null;
                }
                self.statement_references
                    .insert(key as i64, LsValue::I64(should_store as i64));
                // Go: ls.Decode(s[2:]), i.e. [shouldStore, rest...] is evaluated as a step: with
                // shouldStore == 1 that is a BLOCK running the rest, with 0 nothing runs.
                self.decode_step(&s[2..]);
            }
            CALL_STORED_PROCEDURE => match step_data.first() {
                Some(Value::String(name)) => self.handle_stored_procedure(name, &step_data[1..]),
                _ => tracing::debug!(
                    "Unexpected step data in CALL_STORED_PROCEDURE (expected string)"
                ),
            },
            UNDEFINED => return LsValue::Null,
            I64_FROM_STRING => {
                let Some(Value::String(s)) = step_data.first() else {
                    tracing::debug!("Unexpected step data in I64_FROM_STRING (expected string)");
                    return LsValue::Null;
                };
                // Go strconv.ParseInt(s, 10, 64): optional sign, decimal digits, in range.
                return match s.parse::<i64>() {
                    Ok(i) => LsValue::I64(i),
                    Err(_) => {
                        tracing::debug!("[I64_FROM_STRING] failed to convert string to int64");
                        LsValue::Int(0)
                    }
                };
            }
            IF => {
                let Some(statement) = step_data.first() else {
                    tracing::debug!("IF without a condition");
                    return LsValue::Null;
                };
                let LsValue::I64(result) = self.decode(statement) else {
                    tracing::debug!("Failed to decode statement in IF (expected int64)");
                    return LsValue::Null;
                };
                if result > 0 {
                    match step_data.get(1) {
                        Some(then) => {
                            self.decode(then);
                        }
                        None => tracing::debug!("IF without a then branch"),
                    }
                } else if let Some(otherwise) = step_data.get(2)
                    && !otherwise.is_null()
                {
                    self.decode(otherwise);
                }
            }
            NOT => {
                // Go returns the operand unchanged ("TODO why is this just returning the value?").
                let operand = step_data.first().map(|v| self.decode(v));
                return match operand {
                    Some(LsValue::I64(v)) => LsValue::I64(v),
                    _ => {
                        tracing::debug!("Unexpected step data in NOT (expected int64)");
                        LsValue::Null
                    }
                };
            }
            NATIVE_OP_CURRENT_TIME => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
                    .unwrap_or(0);
                return LsValue::I64(now);
            }
            CALL_NATIVE_OPERATION => {
                tracing::debug!("Call native operation (not supported)");
                return LsValue::Null;
            }
            NATIVE_OP_MAP_CREATE => return LsValue::Map(Default::default()),
            NATIVE_OP_MAP_SET => self.map_set(step_data),
            NATIVE_OP_ARRAY_CREATE => return LsValue::Array(Vec::new()),
            NATIVE_OP_ARRAY_APPEND => {
                let arr = step_data.first().map(|v| self.decode(v));
                let Some(LsValue::Array(mut arr)) = arr else {
                    tracing::debug!(
                        "Unexpected step data in NATIVE_OP_ARRAY_APPEND (expected array)"
                    );
                    return LsValue::Null;
                };
                let item = step_data.get(1).map(|v| self.decode(v)).unwrap_or_default();
                arr.push(item);
                return LsValue::Array(arr);
            }
            NATIVE_OP_ARRAY_GET_SIZE => {
                return match step_data.first().map(|v| self.decode(v)) {
                    Some(LsValue::Array(arr)) => LsValue::Int(arr.len() as i64),
                    _ => {
                        tracing::debug!(
                            "Unexpected step data in NATIVE_OP_ARRAY_GET_SIZE (expected array)"
                        );
                        LsValue::Null
                    }
                };
            }
            LOGGER_LOG => {
                tracing::debug!(log = ?step_data.first(), "Facebook server log");
                return LsValue::Null;
            }
            I64_ADD => {
                return match self.decode_i64_pair(step_data) {
                    Some((a, b)) => LsValue::I64(a.wrapping_add(b)),
                    None => {
                        tracing::debug!("Unexpected step data in I64_ADD (expected int64)");
                        LsValue::Null
                    }
                };
            }
            I64_EQUAL => {
                return match self.decode_i64_pair(step_data) {
                    Some((a, b)) => LsValue::Bool(a == b),
                    None => {
                        tracing::debug!("Unexpected step data in I64_EQUAL (expected int64)");
                        LsValue::Null
                    }
                };
            }
            TO_BLOB => {
                let Some(Value::String(b64)) = step_data.first() else {
                    tracing::debug!("Unexpected step data in TO_BLOB (expected string)");
                    return LsValue::Null;
                };
                return match decode_base64_std(b64) {
                    Some(bytes) => LsValue::Bytes(bytes),
                    None => {
                        tracing::debug!("Failed to decode blob (bad base64)");
                        LsValue::Null
                    }
                };
            }
            other => {
                tracing::debug!(step_type = other, "Got unknown step type");
            }
        }
        LsValue::Null
    }

    /// Decode two operands and require both to be int64 (Go `.(int64)` on each, first then second).
    fn decode_i64_pair(&mut self, step_data: &[Value]) -> Option<(i64, i64)> {
        let first = self.decode(step_data.first()?).as_i64()?;
        let second = self.decode(step_data.get(1)?).as_i64()?;
        Some((first, second))
    }

    /// NATIVE_OP_MAP_SET `[55, map, key, value]` (decode.go:131). Go maps are references, so
    /// setting a key on a map obtained with `[2, slot]` (LOAD) updates the stored map.
    fn map_set(&mut self, step_data: &[Value]) {
        let Some(target) = step_data.first() else {
            tracing::debug!("NATIVE_OP_MAP_SET without operands");
            return;
        };
        let LsValue::Map(_) = self.decode(target) else {
            tracing::debug!("Unexpected step data in NATIVE_OP_MAP_SET (expected map)");
            return;
        };
        let key = step_data.get(1).map(|v| self.decode(v)).unwrap_or_default();
        let value = step_data.get(2).map(|v| self.decode(v)).unwrap_or_default();
        let key = match key {
            LsValue::Str(s) => s,
            other => {
                tracing::debug!(key_type = other.kind(), "Map set contains non-string key");
                other.go_format()
            }
        };
        if let Some(slot) = load_slot(target)
            && let Some(LsValue::Map(stored)) = self.statement_references.get_mut(&slot)
        {
            stored.insert(key, value);
        }
        // Otherwise the map was a temporary nobody else can see; the update is lost, as in Go.
    }

    /// Go `handleStoredProcedure` (decode.go:212).
    fn handle_stored_procedure(&mut self, reference_name: &str, data: &[Value]) {
        let dependencies = self.dependencies;
        let Some(dep_reference) = dependencies.get(reference_name) else {
            tracing::debug!(reference_name, "Skipping dependency with no reference");
            tracing::trace!(reference_name, ?data, "skipped stored procedure data");
            self.table.add_unknown(reference_name);
            return;
        };
        if !LsTable::has_field(dep_reference) {
            tracing::debug!(
                reference_name,
                ls_type = %dep_reference,
                "Skipping dependency with unrecognized type"
            );
            tracing::trace!(reference_name, ?data, "skipped stored procedure data");
            self.table.add_unknown(reference_name);
            return;
        }
        // Arguments are decoded before the row is added: calls nested in arguments come first.
        let decoded: Vec<LsValue> = data.iter().map(|d| self.decode(d)).collect();
        self.table.push_row(dep_reference, decoded);
    }
}

/// The slot of a LOAD step `[2, slot]`, if `v` is one.
fn load_slot(v: &Value) -> Option<i64> {
    let step = v.as_array()?;
    if step.first()?.as_f64()? as i64 != step_type::LOAD {
        return None;
    }
    Some(step.get(1)?.as_f64()? as i64)
}

/// Go `base64.StdEncoding.DecodeString`: standard alphabet, padding required, `\r` and `\n`
/// ignored, trailing bits not checked.
fn decode_base64_std(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let input: Vec<u8> = s.bytes().filter(|&b| b != b'\r' && b != b'\n').collect();
    if !input.len().is_multiple_of(4) {
        return None;
    }
    let chunks = input.len() / 4;
    let mut out = Vec::with_capacity(chunks * 3);
    for (ci, chunk) in input.chunks_exact(4).enumerate() {
        let mut n: u32 = 0;
        let mut pad = 0;
        for (i, &c) in chunk.iter().enumerate() {
            if c == b'=' {
                // Padding only at the end of the last quantum, at positions 2 and 3.
                if ci + 1 != chunks || i < 2 {
                    return None;
                }
                pad += 1;
                n <<= 6;
            } else {
                if pad > 0 {
                    return None;
                }
                n = (n << 6) | val(c)?;
            }
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::table::*;
    use serde_json::json;

    /// `[19, "<n>"]`
    fn i64v(n: i64) -> Value {
        json!([19, n.to_string()])
    }

    /// `[9]`
    fn undef() -> Value {
        json!([9])
    }

    /// `[5, name, args...]`
    fn call(name: &str, args: Vec<Value>) -> Value {
        let mut v = vec![json!(5), json!(name)];
        v.extend(args);
        Value::Array(v)
    }

    /// `n` undefined arguments with some positions set.
    fn args(n: usize, set: &[(usize, Value)]) -> Vec<Value> {
        let mut v = vec![undef(); n];
        for (i, val) in set {
            v[*i] = val.clone();
        }
        v
    }

    fn block(steps: Vec<Value>) -> Value {
        let mut v = vec![json!(1)];
        v.extend(steps);
        Value::Array(v)
    }

    fn deps(names: &[&str]) -> HashMap<String, String> {
        let sp: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        sp_to_dep_map(&sp)
    }

    fn decode(steps: Value, names: &[&str]) -> LsTable {
        decode_steps(&steps, &deps(names))
    }

    #[test]
    fn sp_to_dep_map_maps_known_and_skips_unknown() {
        let m = deps(&[
            "insertMessage",
            "upsertSequenceId",
            "addPollVoteV2",
            "noSuchProc",
        ]);
        assert_eq!(
            m.get("insertMessage").map(String::as_str),
            Some("LSInsertMessage")
        );
        assert_eq!(
            m.get("upsertSequenceId").map(String::as_str),
            Some("LSUpsertSequenceId")
        );
        assert_eq!(
            m.get("addPollVoteV2").map(String::as_str),
            Some("LSAddPollVoteV2")
        );
        assert!(!m.contains_key("noSuchProc"));
        // Every SP_TABLE target is an LsTable field.
        for (sp, field) in SP_TABLE {
            assert!(LsTable::has_field(field), "{sp} -> {field}");
        }
    }

    #[test]
    fn insert_message_full_row() {
        let a = args(
            81,
            &[
                (0, json!("hello world")),
                (2, i64v(80)),
                (3, i64v(100_000_000_123_456)),
                (5, i64v(1_700_000_000_123)),
                (6, i64v(1_700_000_000_123)),
                (7, i64v(0)),
                (8, json!("mid.$cAAA")),
                (9, json!("7166666666666666666")),
                (10, i64v(4242)),
                (12, json!(false)),
                (15, i64v(3)),
                (17, json!(false)),
                (39, i64v(2)),
                (42, i64v(7)),
                (43, json!(true)),
                (49, i64v(3)),
                (52, i64v(1)),
                (74, json!("translated")),
                (80, json!(true)),
            ],
        );
        let t = decode(block(vec![call("insertMessage", a)]), &["insertMessage"]);
        assert_eq!(t.ls_insert_message.len(), 1);
        let m = &t.ls_insert_message[0];
        assert_eq!(m.text, "hello world");
        assert_eq!(m.authority_level, 80);
        assert_eq!(m.thread_key, 100_000_000_123_456);
        assert_eq!(m.timestamp_ms, 1_700_000_000_123);
        assert_eq!(m.primary_sort_key, 1_700_000_000_123);
        assert_eq!(m.message_id, "mid.$cAAA");
        assert_eq!(m.offline_threading_id, "7166666666666666666");
        assert_eq!(m.sender_id, 4242);
        assert!(!m.is_admin_message);
        assert_eq!(m.send_status, 3);
        assert_eq!(m.reply_attachment_type, AttachmentType::IMAGE);
        // `any` column keeps whatever was decoded.
        assert_eq!(m.reply_type, Some(LsValue::I64(7)));
        assert!(m.is_forwarded);
        assert_eq!(
            m.cannot_unsend_reason,
            MessageUnsendabilityStatus::DENY_FOR_NON_SENDER
        );
        assert_eq!(m.displayed_content_types, DisplayedContentTypes::TEXT_MSG);
        assert_eq!(m.translated_text, "translated");
        assert!(m.is_exclusive_to_subthread);
        // Every argument was either consumed or undefined.
        assert!(m.unrecognized.is_empty());
        assert!(t.unknown.is_empty());
    }

    #[test]
    fn delete_then_insert_thread_chat_list_columns() {
        let a = args(
            90,
            &[
                (0, i64v(1_700_000_001_000)),
                (1, i64v(1_700_000_000_500)),
                (2, json!("Alice: see you")),
                (3, json!("Weekend plans")),
                (4, json!("https://scontent.example/pic.jpg")),
                (7, i64v(555)),
                (9, i64v(2)),
                (10, json!("inbox")),
                (18, i64v(1001)),
                (35, i64v(0)),
                (66, i64v(1)),
                (83, json!(false)),
                (89, i64v(4)),
            ],
        );
        let t = decode(
            call("deleteThenInsertThread", a),
            &["deleteThenInsertThread"],
        );
        let th = &t.ls_delete_then_insert_thread[0];
        assert_eq!(th.last_activity_timestamp_ms, 1_700_000_001_000);
        assert_eq!(th.last_read_watermark_timestamp_ms, 1_700_000_000_500);
        assert_eq!(th.snippet, "Alice: see you");
        assert_eq!(th.thread_name, "Weekend plans");
        assert_eq!(th.thread_picture_url, "https://scontent.example/pic.jpg");
        assert_eq!(th.thread_key, 555);
        assert_eq!(th.thread_type, ThreadType::GROUP_THREAD);
        assert!(!th.thread_type.is_one_to_one());
        assert_eq!(th.folder_name, "inbox");
        assert_eq!(th.snippet_sender_contact_id, 1001);
        assert_eq!(th.sync_group, 1);
        assert_eq!(th.read_receipts_disabled_v2, Some(LsValue::Bool(false)));
        assert_eq!(th.unread_message_count, 4);
        assert!(th.unrecognized.is_empty());
    }

    #[test]
    fn short_argument_list_stops_and_keeps_defaults() {
        // Only 4 arguments for a 90-column table: decoding stops at the first missing index.
        let t = decode(
            call(
                "deleteThenInsertThread",
                vec![i64v(1), i64v(2), json!("snip"), json!("name")],
            ),
            &["deleteThenInsertThread"],
        );
        let th = &t.ls_delete_then_insert_thread[0];
        assert_eq!(th.last_activity_timestamp_ms, 1);
        assert_eq!(th.thread_name, "name");
        assert_eq!(th.thread_key, 0);
        // No arguments at all still gives a (default) row.
        let t = decode(call("deleteMessage", vec![]), &["deleteMessage"]);
        assert_eq!(t.ls_delete_message, vec![LsDeleteMessage::default()]);
    }

    #[test]
    fn wrong_types_go_to_unrecognized() {
        // thread_key wants int64: a plain JSON number is a Go float64 and is rejected.
        // message_id wants a string: an int64 is rejected. Extra arguments are kept too.
        let t = decode(
            call("deleteMessage", vec![json!(123), i64v(5), json!("extra")]),
            &["deleteMessage"],
        );
        let d = &t.ls_delete_message[0];
        assert_eq!(d.thread_key, 0);
        assert_eq!(d.message_id, "");
        assert_eq!(d.unrecognized.get(&0), Some(&LsValue::Float(123.0)));
        assert_eq!(d.unrecognized.get(&1), Some(&LsValue::I64(5)));
        assert_eq!(d.unrecognized.get(&2), Some(&LsValue::Str("extra".into())));
    }

    #[test]
    fn unknown_procedures_are_recorded_once() {
        let steps = block(vec![
            call("someNewProcedure", vec![i64v(1)]),
            call("someNewProcedure", vec![i64v(2)]),
            call("insertMessage", vec![json!("x")]),
            call("anotherOne", vec![]),
        ]);
        // insertMessage is not in the dependency map: also unknown (Go skips it).
        let t = decode(steps.clone(), &["someNewProcedure"]);
        assert!(t.is_empty());
        assert_eq!(
            t.unknown,
            vec!["someNewProcedure", "insertMessage", "anotherOne"]
        );
        // A dependency that points to a field we do not have.
        let mut d = HashMap::new();
        d.insert("insertMessage".to_owned(), "LSNoSuchTable".to_owned());
        let t = decode_steps(&steps, &d);
        assert_eq!(
            t.unknown,
            vec!["someNewProcedure", "insertMessage", "anotherOne"]
        );
    }

    #[test]
    fn if_else_branches() {
        let then_call = call("deleteMessage", vec![i64v(1), json!("then")]);
        let else_call = call("deleteMessage", vec![i64v(2), json!("else")]);
        let names = ["deleteMessage"];
        let ids = |t: &LsTable| -> Vec<String> {
            t.ls_delete_message
                .iter()
                .map(|d| d.message_id.clone())
                .collect()
        };

        let t = decode(json!([23, i64v(1), then_call, else_call]), &names);
        assert_eq!(ids(&t), ["then"]);
        let t = decode(json!([23, i64v(0), then_call, else_call]), &names);
        assert_eq!(ids(&t), ["else"]);
        let t = decode(json!([23, i64v(-3), then_call, else_call]), &names);
        assert_eq!(ids(&t), ["else"]);
        // No else branch / null else branch.
        let t = decode(json!([23, i64v(0), then_call]), &names);
        assert!(t.is_empty());
        let t = decode(json!([23, i64v(0), then_call, null]), &names);
        assert!(t.is_empty());
        // Condition that is not an int64 (a bool from I64_EQUAL, a float, a string): nothing runs.
        let t = decode(
            json!([23, [30, i64v(1), i64v(1)], then_call, else_call]),
            &names,
        );
        assert!(t.is_empty());
        let t = decode(json!([23, 1, then_call, else_call]), &names);
        assert!(t.is_empty());
        // NOT returns its operand (Go behaviour), so [26, 1] is still true.
        let t = decode(json!([23, [26, i64v(1)], then_call, else_call]), &names);
        assert_eq!(ids(&t), ["then"]);
        // Nested if inside a block inside a then branch.
        let inner = json!([
            23,
            i64v(1),
            block(vec![else_call.clone(), then_call.clone()])
        ]);
        let t = decode(block(vec![json!([23, i64v(5), inner])]), &names);
        assert_eq!(ids(&t), ["else", "then"]);
    }

    #[test]
    fn store_and_load() {
        let steps = block(vec![
            json!([3, 0, i64v(777)]),
            json!([3, 1, "stored text"]),
            call(
                "updateTypingIndicator",
                vec![json!([2, 0]), i64v(9), json!(true)],
            ),
            call("deleteMessage", vec![json!([2, 0]), json!([2, 1])]),
            // Missing slot: Go returns int(0), which an int64 column rejects.
            call("deleteMessage", vec![json!([2, 42]), json!("m")]),
            // A stored condition.
            json!([3, 2, i64v(1)]),
            json!([
                23,
                [2, 2],
                call("deleteMessage", vec![i64v(3), json!("cond")])
            ]),
        ]);
        let t = decode(steps, &["updateTypingIndicator", "deleteMessage"]);
        let typing = &t.ls_update_typing_indicator[0];
        assert_eq!(
            (typing.thread_key, typing.sender_id, typing.is_typing),
            (777, 9, true)
        );
        assert_eq!(t.ls_delete_message[0].thread_key, 777);
        assert_eq!(t.ls_delete_message[0].message_id, "stored text");
        assert_eq!(t.ls_delete_message[1].thread_key, 0);
        assert_eq!(
            t.ls_delete_message[1].unrecognized.get(&0),
            Some(&LsValue::Int(0))
        );
        assert_eq!(t.ls_delete_message[2].message_id, "cond");
    }

    #[test]
    fn store_array_runs_rest_only_when_flag_is_one() {
        let c = |id: &str| call("deleteMessage", vec![i64v(1), json!(id)]);
        let steps = block(vec![
            // [4, slot, 1, steps...]: stores int64(1) and runs the steps as a block.
            json!([4, 0, 1, c("a"), c("b")]),
            // [4, slot, 0, ...]: stores 0, runs nothing.
            json!([4, 1, 0, c("never")]),
            // The stored flags are int64 and usable as conditions.
            json!([23, [2, 0], c("flag0"), c("not0")]),
            json!([23, [2, 1], c("flag1"), c("not1")]),
            // hasPollAttachmentNewerThan special case: stores 0, does not call anything.
            json!([4, 2, 1, [5, "hasPollAttachmentNewerThan", i64v(1), i64v(2)]]),
            json!([23, [2, 2], c("poll"), c("nopoll")]),
        ]);
        let t = decode(steps, &["deleteMessage", "hasPollAttachmentNewerThan"]);
        let ids: Vec<&str> = t
            .ls_delete_message
            .iter()
            .map(|d| d.message_id.as_str())
            .collect();
        assert_eq!(ids, ["a", "b", "flag0", "not1", "nopoll"]);
        assert!(t.unknown.is_empty());
    }

    #[test]
    fn arithmetic_and_native_ops() {
        let steps = block(vec![
            json!([3, 0, [69, i64v(40), i64v(2)]]),
            call("deleteMessage", vec![json!([2, 0]), json!("sum")]),
            // CURRENT_TIME is an int64 (ms).
            call(
                "updateTypingIndicator",
                vec![json!([60]), json!([30, i64v(1), i64v(1)])],
            ),
            // I64_ADD with a non-int operand gives nil: the column stays at its default.
            call(
                "deleteMessage",
                vec![json!([69, i64v(1), 2]), json!("bad sum")],
            ),
            // Arrays: create / append / size (size is a Go int, not an int64).
            json!([3, 1, [51, [51, [50], "x"], i64v(3)]]),
            call("deleteMessage", vec![json!([52, [2, 1]]), json!("size")]),
            // Unsupported opcodes evaluate to nil.
            call(
                "deleteMessage",
                vec![json!([97, i64v(1), i64v(2), i64v(3)]), json!("ternary")],
            ),
        ]);
        let t = decode(steps, &["deleteMessage", "updateTypingIndicator"]);
        assert_eq!(t.ls_delete_message[0].thread_key, 42);
        let typing = &t.ls_update_typing_indicator[0];
        assert!(typing.thread_key > 1_600_000_000_000);
        assert!(!typing.is_typing);
        // The bool result of I64_EQUAL does not fit the int64 sender_id column: as in Go
        // (decode.go: a type mismatch `continue`s without clearing the value), it is kept
        // in `unrecognized`.
        assert_eq!(typing.unrecognized.get(&1), Some(&LsValue::Bool(true)));
        assert_eq!(typing.sender_id, 0);
        assert_eq!(t.ls_delete_message[1].thread_key, 0);
        assert!(t.ls_delete_message[1].unrecognized.is_empty());
        assert_eq!(
            t.ls_delete_message[2].unrecognized.get(&0),
            Some(&LsValue::Int(2))
        );
        assert_eq!(t.ls_delete_message[3].thread_key, 0);
    }

    #[test]
    fn i64_equal_result_goes_to_unrecognized_of_bool_mismatch() {
        // updateTypingIndicator(thread_key: int64, sender_id: int64, is_typing: bool)
        let t = decode(
            call(
                "updateTypingIndicator",
                vec![
                    i64v(1),
                    json!([30, i64v(1), i64v(1)]),
                    json!([30, i64v(1), i64v(2)]),
                ],
            ),
            &["updateTypingIndicator"],
        );
        let typing = &t.ls_update_typing_indicator[0];
        assert_eq!(typing.unrecognized.get(&1), Some(&LsValue::Bool(true)));
        assert!(!typing.is_typing);
    }

    #[test]
    fn maps_through_load_are_shared() {
        let steps = block(vec![
            json!([3, 0, [53]]),
            json!([55, [2, 0], "k", i64v(5)]),
            json!([55, [2, 0], i64v(7), "seven"]),
            // Setting a key on a temporary map changes nothing visible.
            json!([55, [53], "lost", true]),
            // Pass the map as an `any` column (insertNewMessageRange arg 9 "Unknown").
            call(
                "insertNewMessageRange",
                vec![
                    i64v(1),
                    i64v(2),
                    i64v(3),
                    json!("min"),
                    json!("max"),
                    i64v(4),
                    i64v(5),
                    json!(true),
                    json!(false),
                    json!([2, 0]),
                ],
            ),
        ]);
        let t = decode(steps, &["insertNewMessageRange"]);
        let r = &t.ls_insert_new_message_range[0];
        assert_eq!(r.thread_key, 1);
        assert_eq!(r.min_message_id, "min");
        assert!(r.has_more_before && !r.has_more_after);
        let Some(LsValue::Map(m)) = &r.unknown else {
            panic!("expected a map, got {:?}", r.unknown);
        };
        assert_eq!(m.get("k"), Some(&LsValue::I64(5)));
        assert_eq!(m.get("7"), Some(&LsValue::Str("seven".into())));
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn plain_json_values_pass_through() {
        // A JSON object at argument position is a map; nested arrays inside it are not steps.
        let t = decode(
            call(
                "insertNewMessageRange",
                args(10, &[(9, json!({"a": [1, "b"], "n": null}))]),
            ),
            &["insertNewMessageRange"],
        );
        let mut expected = std::collections::BTreeMap::new();
        expected.insert(
            "a".to_owned(),
            LsValue::Array(vec![LsValue::Float(1.0), LsValue::Str("b".into())]),
        );
        expected.insert("n".to_owned(), LsValue::Null);
        assert_eq!(
            t.ls_insert_new_message_range[0].unknown,
            Some(LsValue::Map(expected))
        );
    }

    #[test]
    fn to_blob_and_base64() {
        assert_eq!(decode_base64_std("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(decode_base64_std("aGVsbG8h"), Some(b"hello!".to_vec()));
        assert_eq!(decode_base64_std("aGVs\nbA=="), Some(b"hell".to_vec()));
        assert_eq!(decode_base64_std(""), Some(vec![]));
        assert_eq!(decode_base64_std("aGVsbG8"), None);
        assert_eq!(decode_base64_std("a==="), None);
        assert_eq!(decode_base64_std("aG=sbG8="), None);
        assert_eq!(decode_base64_std("aGVs*G8="), None);
        let t = decode(
            call(
                "insertNewMessageRange",
                args(10, &[(9, json!([16, "AQID"]))]),
            ),
            &["insertNewMessageRange"],
        );
        assert_eq!(
            t.ls_insert_new_message_range[0].unknown,
            Some(LsValue::Bytes(vec![1, 2, 3]))
        );
        let t = decode(
            call("insertNewMessageRange", args(10, &[(9, json!([16, "!!"]))])),
            &["insertNewMessageRange"],
        );
        assert_eq!(t.ls_insert_new_message_range[0].unknown, None);
    }

    #[test]
    fn i64_from_string_edge_cases() {
        let t = decode(
            block(vec![
                call(
                    "deleteMessage",
                    vec![json!([19, "-9223372036854775808"]), json!("min")],
                ),
                call("deleteMessage", vec![json!([19, "+12"]), json!("plus")]),
                // Out of range / not a number: Go returns int(0).
                call(
                    "deleteMessage",
                    vec![json!([19, "9223372036854775808"]), json!("big")],
                ),
                call("deleteMessage", vec![json!([19, " 1"]), json!("space")]),
                // Not a string: nil.
                call("deleteMessage", vec![json!([19, 5]), json!("num")]),
            ]),
            &["deleteMessage"],
        );
        let d = &t.ls_delete_message;
        assert_eq!(d[0].thread_key, i64::MIN);
        assert_eq!(d[1].thread_key, 12);
        assert_eq!(d[2].unrecognized.get(&0), Some(&LsValue::Int(0)));
        assert_eq!(d[3].unrecognized.get(&0), Some(&LsValue::Int(0)));
        assert!(d[4].unrecognized.is_empty());
        assert_eq!(d[4].thread_key, 0);
    }

    #[test]
    fn condition_field_indexes() {
        // threadsRangesQuery: reference_thread_key is arg 4 if is_after else 3,
        // reference_activity_timestamp is arg 5 if is_after else 6.
        let mk = |is_after: bool| {
            call(
                "threadsRangesQuery",
                vec![
                    i64v(0),
                    json!(false),
                    json!(is_after),
                    i64v(3),
                    i64v(4),
                    i64v(5),
                    i64v(6),
                    i64v(7),
                    json!(true),
                ],
            )
        };
        let t = decode(block(vec![mk(true), mk(false)]), &["threadsRangesQuery"]);
        let after = &t.ls_threads_ranges_query[0];
        assert_eq!(
            (
                after.reference_thread_key,
                after.reference_activity_timestamp
            ),
            (4, 5)
        );
        assert_eq!(after.additional_pages_to_fetch, 7);
        assert!(after.unknown8);
        // The unused arguments are unrecognized.
        assert_eq!(
            after.unrecognized.keys().copied().collect::<Vec<_>>(),
            vec![3, 6]
        );
        let before = &t.ls_threads_ranges_query[1];
        assert_eq!(
            (
                before.reference_thread_key,
                before.reference_activity_timestamp
            ),
            (3, 6)
        );
        assert_eq!(
            before.unrecognized.keys().copied().collect::<Vec<_>>(),
            vec![4, 5]
        );
    }

    #[test]
    fn pointer_and_duplicate_index_columns() {
        let t = decode(
            block(vec![
                call(
                    "resetUserBlockStatus",
                    vec![i64v(10), i64v(1), json!(true), i64v(2), i64v(99)],
                ),
                call(
                    "resetUserBlockStatus",
                    vec![i64v(11), i64v(1), json!(true), undef()],
                ),
            ]),
            &["resetUserBlockStatus"],
        );
        assert_eq!(
            t.ls_reset_user_block_status[0].blocked_by_viewer_status,
            Some(2)
        );
        assert_eq!(
            t.ls_reset_user_block_status[1].blocked_by_viewer_status,
            None
        );

        // applyNewGroupThread declares index 6 twice: the first field takes it.
        let t = decode(
            call(
                "applyNewGroupThread",
                args(17, &[(0, json!("otid")), (1, i64v(5)), (6, i64v(66))]),
            ),
            &["applyNewGroupThread"],
        );
        let g = &t.ls_apply_new_group_thread[0];
        assert_eq!(g.last_activity_timestamp_ms, 66);
        assert_eq!(g.last_read_watermark_timestamp_ms, 0);
        assert_eq!(g.otid_of_first_message, "otid");
    }

    #[test]
    fn nested_calls_in_arguments_come_first() {
        let inner = call("deleteMessage", vec![i64v(1), json!("inner")]);
        let t = decode(
            call("updateTypingIndicator", vec![i64v(1), inner, json!(true)]),
            &["deleteMessage", "updateTypingIndicator"],
        );
        assert_eq!(t.ls_delete_message[0].message_id, "inner");
        // The call itself evaluates to nil.
        assert_eq!(t.ls_update_typing_indicator[0].sender_id, 0);
        assert!(t.ls_update_typing_indicator[0].is_typing);
    }

    #[test]
    fn garbage_never_panics() {
        let all: Vec<&str> = SP_TABLE.iter().map(|(sp, _)| *sp).collect();
        let d = deps(&all);
        let cases = vec![
            json!(null),
            json!(1),
            json!("x"),
            json!({}),
            json!([]),
            json!([[]]),
            json!(["x"]),
            json!([null]),
            json!([1.9, [5, "deleteMessage", [19, "1"]]]),
            json!([1, 2, "x", null, [], [[]]]),
            json!([2]),
            json!([2, "x"]),
            json!([3]),
            json!([3, 0]),
            json!([3, "k", 1]),
            json!([4]),
            json!([4, 0]),
            json!([4, 0, 5]),
            json!([4, 0, 5, 7]),
            json!([4, 0, 23]),
            json!([4, "a", "b"]),
            json!([5]),
            json!([5, 3]),
            json!([
                5,
                "deleteMessage",
                [5],
                [23],
                [2],
                [55],
                [51],
                [52],
                [69],
                [30],
                [16],
                [26]
            ]),
            json!([5, "deleteThenInsertThread", {"a": 1}, [1, [9]], 1e300, -0.0]),
            json!([16]),
            json!([16, 1]),
            json!([19]),
            json!([23]),
            json!([23, [19, "1"]]),
            json!([26]),
            json!([30]),
            json!([30, [19, "1"]]),
            json!([49]),
            json!([51]),
            json!([51, [50]]),
            json!([52]),
            json!([55]),
            json!([55, [53]]),
            json!([55, [2, 0]]),
            json!([69]),
            json!([-1]),
            json!([1e30]),
            json!([9999999, 1, 2]),
        ];
        for c in cases {
            let _ = decode_steps(&c, &d);
            let _ = decode_steps(&json!([1, c.clone()]), &d);
            let _ = decode_steps(&json!([5, "insertMessage", c.clone(), c]), &d);
        }
        // Deep nesting is cut off instead of overflowing the stack. Payloads from the
        // network are parsed by serde_json, which refuses nesting deeper than 128, so 120
        // levels (past MAX_DEPTH) is the deepest real input. Much deeper `Value`s built in
        // memory overflow a debug-build test thread on their own when dropped.
        let mut deep = json!([9]);
        for _ in 0..120 {
            deep = json!([1, deep]);
        }
        let _ = decode_steps(&deep, &d);
        let mut deep = json!([9]);
        for _ in 0..60 {
            deep = json!([23, [19, "1"], deep]);
        }
        let _ = decode_steps(&deep, &d);
    }

    #[test]
    fn every_table_decodes_full_and_empty_argument_lists() {
        let all: Vec<&str> = SP_TABLE.iter().map(|(sp, _)| *sp).collect();
        let d = deps(&all);
        let values = [
            i64v(1),
            json!("s"),
            json!(true),
            json!(1.5),
            undef(),
            json!([53]),
        ];
        let mut expected_rows = 0;
        for (sp, _) in SP_TABLE {
            for v in &values {
                let steps = block(vec![call(sp, vec![v.clone(); 200]), call(sp, vec![])]);
                let t = decode_steps(&steps, &d);
                expected_rows = 2;
                assert_eq!(t.row_count(), expected_rows, "{sp}");
                assert!(t.unknown.is_empty(), "{sp}");
            }
        }
        assert_eq!(expected_rows, 2);
    }

    #[test]
    fn parse_publish_payload_realistic_sync_response() {
        // A mailbox sync response shaped like the ones the socket receives.
        let steps = json!([
            1,
            [
                5,
                "executeFirstBlockForSyncTransaction",
                [19, "1"],
                [19, "5"],
                "cursor-a",
                "cursor-b",
                [9],
                true,
                [19, "0"],
                false,
                [19, "1"]
            ],
            [
                1,
                [
                    5,
                    "deleteThenInsertThread",
                    [19, "1700000002000"],
                    [19, "1700000001000"],
                    "Bob: hi",
                    [9],
                    [9],
                    false,
                    [19, "80"],
                    [19, "100100"],
                    [19, "0"],
                    [19, "1"]
                ],
                [
                    5,
                    "verifyContactRowExists",
                    [19, "100100"],
                    [19, "1"],
                    "https://pic",
                    "Bob Example",
                    [19, "1"],
                    [9],
                    [19, "0"],
                    [19, "0"],
                    "bob example",
                    false,
                    false,
                    [19, "0"],
                    true,
                    false,
                    [19, "80"],
                    [19, "0"],
                    [19, "0"],
                    [19, "0"],
                    [19, "2"],
                    [19, "3"],
                    "bob.ex",
                    "Bob"
                ],
                [
                    23,
                    [19, "1"],
                    [
                        5,
                        "upsertMessage",
                        "hi",
                        [9],
                        [19, "80"],
                        [19, "100100"],
                        [9],
                        [19, "1700000002000"],
                        [19, "1700000002000"],
                        [19, "0"],
                        "mid.$x1",
                        "6000000000000000001",
                        [19, "100100"]
                    ],
                    [5, "insertMessage", "never"]
                ],
                [
                    5,
                    "updateReadReceipt",
                    [19, "1700000002000"],
                    [19, "100100"],
                    [19, "100100"],
                    [19, "1700000002001"]
                ]
            ],
            [
                5,
                "upsertSyncGroupThreadsRange",
                [19, "1"],
                [19, "0"],
                [19, "1699999999000"],
                true,
                false,
                [19, "100099"]
            ],
            [5, "upsertSequenceId", [19, "4242"]],
            [
                5,
                "executeFinallyBlockForSyncTransaction",
                false,
                [19, "1"],
                [19, "5"]
            ],
            [
                5,
                "mciTraceLog",
                [19, "1"],
                "trace",
                [9],
                [19, "2"],
                [9],
                "exec",
                [19, "3"]
            ],
            [5, "someFutureProcedure", [19, "1"]]
        ]);
        let payload = json!({"name": null, "step": steps}).to_string();
        let sp: Vec<String> = [
            "executeFirstBlockForSyncTransaction",
            "deleteThenInsertThread",
            "verifyContactRowExists",
            "upsertMessage",
            "insertMessage",
            "updateReadReceipt",
            "upsertSyncGroupThreadsRange",
            "upsertSequenceId",
            "executeFinallyBlockForSyncTransaction",
            "mciTraceLog",
            "someFutureProcedure",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let t = parse_publish_payload(&payload, &sp).unwrap();

        let fb = t.get_ls_execute_first_block_for_sync_transaction_v4();
        assert_eq!(fb.len(), 1);
        assert_eq!(fb[0].database_id, 1);
        assert_eq!(fb[0].epoch_id, 5);
        assert_eq!(fb[0].current_cursor, "cursor-a");
        assert_eq!(fb[0].next_cursor, "cursor-b");
        assert_eq!(fb[0].current_seq_id, 0);
        assert_eq!(fb[0].sync_status, SyncStatus::default());
        assert!(fb[0].send_sync_params);
        assert_eq!(fb[0].sync_channel, 1);

        let th = &t.ls_delete_then_insert_thread[0];
        assert_eq!((th.thread_key, th.snippet.as_str()), (100100, "Bob: hi"));
        assert_eq!(th.thread_type, ThreadType::ONE_TO_ONE);

        let c = &t.ls_verify_contact_row_exists[0];
        assert_eq!(c.contact_id, 100100);
        assert_eq!(c.contact_id_type, ContactIdType::FBID);
        assert_eq!(c.name, "Bob Example");
        assert!(c.can_viewer_message);
        assert_eq!(c.gender, Gender::MALE_SINGULAR);
        assert_eq!(
            c.contact_viewer_relationship,
            ContactViewerRelationship::FACEBOOK_FRIEND
        );
        assert_eq!(c.get_username(), "bob.ex");
        assert_eq!(c.first_name, "Bob");

        assert_eq!(t.ls_upsert_message[0].message_id, "mid.$x1");
        assert_eq!(t.ls_upsert_message[0].sender_id, 100100);
        assert!(t.ls_insert_message.is_empty());

        let rr = &t.ls_update_read_receipt[0];
        assert_eq!(rr.read_watermark_timestamp_ms, 1_700_000_002_000);
        assert_eq!((rr.thread_key, rr.contact_id), (100100, 100100));

        let r = &t.ls_upsert_sync_group_threads_range[0];
        assert_eq!(
            (r.sync_group, r.min_thread_key, r.has_more_before),
            (1, 100099, true)
        );
        assert_eq!(
            t.ls_upsert_sequence_id[0].last_applied_mailbox_sequence_id,
            4242
        );
        let fin = &t.ls_execute_finally_block_for_sync_transaction[0];
        assert_eq!(
            (fin.should_flush, fin.sync_database_id, fin.epoch_id),
            (false, 1, 5)
        );
        assert_eq!(t.ls_mci_trace_log[0].datascript_execute, "exec");
        assert_eq!(t.unknown, vec!["someFutureProcedure"]);
        assert_eq!(
            t.non_nil_fields(),
            vec![
                "LSMciTraceLog",
                "LSExecuteFirstBlockForSyncTransaction",
                "LSUpsertSyncGroupThreadsRange",
                "LSDeleteThenInsertThread",
                "LSUpsertMessage",
                "LSUpdateReadReceipt",
                "LSUpsertSequenceId",
                "LSVerifyContactRowExists",
                "LSExecuteFinallyBlockForSyncTransaction",
            ]
        );
    }

    #[test]
    fn parse_payload_errors_and_shapes() {
        assert!(parse_publish_payload("", &[]).is_err());
        assert!(parse_publish_payload("{", &[]).is_err());
        assert!(parse_publish_payload("[1]", &[]).is_err());
        assert!(parse_publish_payload("{\"name\": 5, \"step\": [1]}", &[]).is_err());
        assert!(parse_publish_payload("null", &[]).unwrap().is_empty());
        assert!(parse_publish_payload("{}", &[]).unwrap().is_empty());
        // Go matches JSON keys case-insensitively.
        let sp = vec!["deleteMessage".to_owned()];
        let t = parse_publish_payload(
            r#"{"Step": [1, [5, "deleteMessage", [19, "1"], "m"]], "name": "x"}"#,
            &sp,
        )
        .unwrap();
        assert_eq!(t.ls_delete_message[0].message_id, "m");
        let data = LightSpeedData::parse(r#"{"name": "n", "step": [9]}"#).unwrap();
        assert_eq!(data.name, "n");
        assert_eq!(data.steps, json!([9]));
    }

    #[test]
    fn dependency_list_from_graphql_shape() {
        let list: Vec<Dependency> = serde_json::from_value(json!([
            {"name": "deleteThenInsertThread", "value": {"__dr": "LSDeleteThenInsertThread"}},
            {"name": "insertMessage", "value": {"__dr": "LSInsertMessage"}},
            {"name": "other"}
        ]))
        .unwrap();
        let m = dependency_list_to_map(&list);
        assert_eq!(m["insertMessage"], "LSInsertMessage");
        assert_eq!(m["other"], "");
        let mut t = LsTable::default();
        decode_steps_into(&mut t, &json!([5, "insertMessage", "a"]), &m);
        decode_steps_into(&mut t, &json!([5, "insertMessage", "b"]), &m);
        decode_steps_into(&mut t, &json!([5, "other", "c"]), &m);
        let texts: Vec<&str> = t
            .ls_insert_message
            .iter()
            .map(|m| m.text.as_str())
            .collect();
        assert_eq!(texts, ["a", "b"]);
        assert_eq!(t.unknown, vec!["other"]);
    }

    #[test]
    fn send_flow_tables() {
        let steps = block(vec![
            call(
                "replaceOptimsiticMessage",
                vec![json!("7000000000000000001"), json!("mid.$new")],
            ),
            call(
                "markOptimisticMessageFailed",
                vec![json!("7000000000000000002"), json!("Failed")],
            ),
            call(
                "handleFailedTask",
                vec![
                    i64v(12),
                    json!("7000000000000000003"),
                    json!("Rate limited"),
                ],
            ),
            call(
                "issueNewError",
                vec![i64v(12), i64v(1545012), json!("Title"), json!("Body")],
            ),
            call(
                "updateSubscriptErrorMessage",
                vec![i64v(5), json!("otid"), json!("Not delivered")],
            ),
            call(
                "checkAuthoritativeMessageExists",
                vec![i64v(5), json!("7000000000000000001")],
            ),
            call("taskExists", vec![i64v(12)]),
            call("removeTask", vec![i64v(12)]),
            call(
                "mailboxTaskCompletionApiOnTaskCompletion",
                vec![i64v(12), json!(true)],
            ),
        ]);
        let all: Vec<&str> = SP_TABLE.iter().map(|(sp, _)| *sp).collect();
        let t = decode(steps, &all);
        let r = &t.ls_replace_optimsitic_message[0];
        assert_eq!(
            (r.offline_threading_id.as_str(), r.message_id.as_str()),
            ("7000000000000000001", "mid.$new")
        );
        assert_eq!(
            t.ls_mark_optimistic_message_failed[0].otid,
            "7000000000000000002"
        );
        assert_eq!(t.ls_handle_failed_task[0].message, "Rate limited");
        assert_eq!(t.ls_issue_new_error[0].error_code, 1545012);
        assert_eq!(
            t.ls_update_subscript_error_message[0].message,
            "Not delivered"
        );
        assert_eq!(t.ls_check_authoritative_message_exists[0].thread_key, 5);
        assert_eq!(t.ls_task_exists[0].task_id, 12);
        assert_eq!(t.ls_remove_task[0].task_id, 12);
        assert!(t.ls_mailbox_task_completion_api_on_task_completion[0].success);
    }
}
// x
// y

#[cfg(test)]
mod depth_tests {
    #[test]
    fn network_payloads_deeper_than_128_are_rejected() {
        let mut payload = String::from("9");
        for _ in 0..200 {
            payload = format!("[1,{payload}]");
        }
        let payload = format!(r#"{{"steps":{payload}}}"#);
        assert!(super::parse_publish_payload(&payload, &[]).is_err());
    }
}
