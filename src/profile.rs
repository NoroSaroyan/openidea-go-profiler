// Projection of profile.proto for the headless MCP tools. Only identifiers and
// source positions recorded in the profile are used. No symbolizer is executed.
use flate2::read::MultiGzDecoder;
use openidea_plugin::Error;
use prost::Message;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

#[derive(Message)]
struct Profile {
    #[prost(message, repeated, tag = "1")]
    metrics: Vec<Pair>,
    #[prost(message, repeated, tag = "2")]
    samples: Vec<Sample>,
    #[prost(message, repeated, tag = "4")]
    locations: Vec<Location>,
    #[prost(message, repeated, tag = "5")]
    functions: Vec<Function>,
    #[prost(string, repeated, tag = "6")]
    strings: Vec<String>,
    #[prost(int64, tag = "10")]
    duration: i64,
    #[prost(uint64, tag = "14")]
    preferred: u64,
}
#[derive(Message)]
struct Pair {
    #[prost(uint64, tag = "1")]
    first: u64,
    #[prost(int64, tag = "2")]
    second: i64,
}
#[derive(Message)]
struct Sample {
    #[prost(uint64, repeated, tag = "1")]
    ids: Vec<u64>,
    #[prost(int64, repeated, tag = "2")]
    values: Vec<i64>,
}
#[derive(Message)]
struct Location {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(message, repeated, tag = "4")]
    lines: Vec<Pair>,
}
#[derive(Message)]
struct Function {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(uint64, tag = "2")]
    name: u64,
    #[prost(uint64, tag = "3")]
    system: u64,
    #[prost(uint64, tag = "4")]
    file: u64,
    #[prost(int64, tag = "5")]
    start: i64,
}

const INVALID: &str = "Invalid or unsupported Go pprof data.";
const LIMIT: &str =
    "Profile too complex for agent analysis. Open it in the Go Optimization window.";
// The webview decodes profiles after delivery. Check the protobuf envelope
// before an import or loopback response can be retained as a binary profile.
pub fn check_transfer(data: &[u8]) -> Result<(), Error> {
    let limit = "Profile too large or complex. Try a shorter capture.";
    if data.len() > 16 << 20 {
        return Err(limit.into());
    }
    checked_bytes(data, 48 << 20, 1_000_000, limit).map(drop)
}

fn checked_bytes<'a>(
    data: &'a [u8],
    max_bytes: usize,
    max_fields: usize,
    limit: &str,
) -> Result<Cow<'a, [u8]>, Error> {
    use prost::encoding::WireType::LengthDelimited;
    let data = if data.starts_with(&[31, 139]) {
        let mut expanded = Vec::new();
        // Check the whole transfer under one limit, including later gzip members.
        MultiGzDecoder::new(data)
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut expanded)
            .map_err(|_| INVALID)?;
        Cow::Owned(expanded)
    } else {
        Cow::Borrowed(data)
    };
    if data.len() > max_bytes {
        return Err(limit.into());
    }
    // Avoid allocating millions of tiny or empty protobuf records.
    let mut bytes = data.as_ref();
    let mut fields = 0;
    let mut metric = false;
    let mut strings = None;
    while !bytes.is_empty() {
        let (tag, wire) = prost::encoding::decode_key(&mut bytes).map_err(|_| INVALID)?;
        fields += 1;
        if fields > max_fields {
            return Err(limit.into());
        }
        if tag == 1 && wire == LengthDelimited && !bytes.starts_with(&[0]) {
            metric = true;
        }
        if tag == 6 && strings.is_none() {
            strings = Some(wire == LengthDelimited && bytes.starts_with(&[0]));
        }
        prost::encoding::skip_field(wire, tag, &mut bytes, Default::default())
            .map_err(|_| INVALID)?;
    }
    if !metric || strings != Some(true) {
        return Err(INVALID.into());
    }
    Ok(data)
}

fn decode(data: &[u8]) -> Result<Profile, Error> {
    let data = checked_bytes(data, 4 << 20, 160_000, LIMIT)?;
    let p = Profile::decode(data.as_ref()).map_err(|_| INVALID)?;
    if p.strings.first().is_none_or(|s| !s.is_empty())
        || p.metrics.is_empty()
        || p.metrics.len() > 32
        || p.duration < 0
    {
        return Err(INVALID.into());
    }
    Ok(p)
}

#[derive(Default)]
struct Cost {
    flat: u64,
    total: u64,
}

pub fn query(data: &[u8], tool: &str, metric: Option<&str>, limit: usize) -> Result<Value, Error> {
    let profile = decode(data)?;
    let string = |id: u64| -> Result<&str, Error> {
        let index = usize::try_from(id).map_err(|_| INVALID)?;
        let s = profile.strings.get(index).ok_or(INVALID)?;
        if s.len() > 4096 {
            return Err(LIMIT.into());
        }
        Ok(s)
    };
    let mut metrics = Vec::new();
    for pair in &profile.metrics {
        let name = string(pair.first)?;
        let unit = string(pair.second as u64)?;
        if name.is_empty() || name.len() > 128 || unit.len() > 128 {
            return Err(INVALID.into());
        }
        metrics.push((name, unit));
    }
    let index = match metric {
        Some(metric) => metrics
            .iter()
            .position(|m| m.0 == metric)
            .ok_or("Unknown sample type. Check profile_summary.")?,
        None => metrics
            .iter()
            .position(|m| Some(m.0) == string(profile.preferred).ok())
            .unwrap_or(metrics.len() - 1),
    };
    let mut locations = BTreeMap::new();
    let mut functions = BTreeMap::new();
    for f in &profile.functions {
        if f.id == 0 || functions.insert(f.id, f).is_some() {
            return Err(INVALID.into());
        }
    }
    for l in &profile.locations {
        if l.id == 0 || locations.insert(l.id, l).is_some() {
            return Err(INVALID.into());
        }
    }
    let mut costs = BTreeMap::<(&str, i64), Cost>::new();
    let mut paths = BTreeMap::<Vec<&str>, u64>::new();
    let mut total = 0u64;
    let mut frames = 0;
    let mut chars = 0usize;
    for sample in &profile.samples {
        if sample.values.len() != metrics.len() || sample.values.iter().any(|n| *n < 0) {
            return Err(INVALID.into());
        }
        let weight = sample.values[index] as u64;
        total = total.checked_add(weight).ok_or(LIMIT)?;
        if weight == 0 {
            continue;
        }
        let mut stack = Vec::new();
        for id in sample.ids.iter().rev() {
            let loc = locations.get(id).ok_or(INVALID)?;
            if loc.lines.is_empty() {
                stack.push(("[unknown]", "", 0));
            }
            for line in loc.lines.iter().rev() {
                if stack.len() >= 1024 {
                    return Err(LIMIT.into());
                }
                if line.first == 0 {
                    stack.push(("[unknown]", "", 0));
                    continue;
                }
                let f = functions.get(&line.first).ok_or(INVALID)?;
                let name = string(if f.name == 0 { f.system } else { f.name })?;
                let file = string(f.file)?;
                chars += name.len() + file.len();
                if chars > 32 << 20 {
                    return Err(LIMIT.into());
                }
                stack.push((
                    name,
                    file,
                    if line.second > 0 {
                        line.second
                    } else {
                        f.start
                    },
                ));
            }
        }
        if stack.is_empty() {
            stack.push(("[unknown]", "", 0));
        }
        frames += stack.len();
        if frames > 300000 || stack.len() > 1024 {
            return Err(LIMIT.into());
        }
        match tool {
            "profile_summary" => {}
            "profile_call_paths" => {
                *paths
                    .entry(stack.iter().map(|f| f.0).collect())
                    .or_default() += weight;
            }
            _ => {
                let mut seen = BTreeSet::new();
                for (i, &(name, file, line)) in stack.iter().enumerate() {
                    let key = if tool == "profile_source_lines" {
                        if file.is_empty() || line <= 0 {
                            continue;
                        }
                        (file, line)
                    } else {
                        (name, 0)
                    };
                    let cost = costs.entry(key).or_default();
                    if seen.insert(key) {
                        cost.total += weight;
                    }
                    if i + 1 == stack.len() {
                        cost.flat += weight;
                    }
                }
            }
        }
    }
    let mut result = json!({"metrics":metrics,"metric":metrics[index].0,"unit":metrics[index].1,"total":total,"durationNs":profile.duration,"samples":profile.samples.len()});
    if tool == "profile_call_paths" {
        let mut ranked: Vec<_> = paths.into_iter().collect();
        ranked.sort_by_key(|r| std::cmp::Reverse(r.1));
        let mut rows = Vec::new();
        let mut budget = 400000usize;
        for (stack, weight) in ranked.into_iter().take(limit) {
            budget = budget
                .checked_sub(stack.iter().map(|s| s.len() + 4).sum())
                .ok_or(LIMIT)?;
            rows.push(json!({"frames":stack,"weight":weight}));
        }
        result["paths"] = Value::Array(rows);
    } else if tool != "profile_summary" {
        let mut ranked: Vec<_> = costs.into_iter().collect();
        ranked.sort_by_key(|(_, cost)| std::cmp::Reverse((cost.flat, cost.total)));
        result["rows"] = Value::Array(
            ranked
                .into_iter()
                .take(limit)
                .map(|((name, line), c)| {
                    if line == 0 {
                        json!({"function":name,"self":c.flat,"total":c.total})
                    } else {
                        json!({"file":name,"line":line,"self":c.flat,"total":c.total})
                    }
                })
                .collect(),
        );
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_recursion_and_signed_input() {
        let mut p = Profile {
            strings: ["", "cpu", "ns", "A", "B", "a.go"]
                .map(String::from)
                .to_vec(),
            metrics: vec![Pair {
                first: 1,
                second: 2,
            }],
            functions: vec![
                Function {
                    id: 1,
                    name: 3,
                    file: 5,
                    ..Default::default()
                },
                Function {
                    id: 2,
                    name: 4,
                    file: 5,
                    ..Default::default()
                },
            ],
            locations: vec![
                Location {
                    id: 1,
                    lines: vec![
                        Pair {
                            first: 1,
                            second: 7,
                        },
                        Pair {
                            first: 2,
                            second: 6,
                        },
                    ],
                },
                Location {
                    id: 2,
                    lines: vec![Pair {
                        first: 1,
                        second: 2,
                    }],
                },
            ],
            samples: vec![
                Sample {
                    ids: vec![1, 2],
                    values: vec![7],
                },
                Sample {
                    ids: vec![2],
                    values: vec![3],
                },
            ],
            ..Default::default()
        };
        let bytes = p.encode_to_vec();
        let run = |tool| query(&bytes, tool, None, 20).unwrap();
        assert_eq!(run("profile_summary")["total"], 10);
        assert_eq!(
            run("profile_top_frames")["rows"][0],
            json!({"function":"A","self":10,"total":10})
        );
        assert_eq!(
            run("profile_call_paths")["paths"][0]["frames"],
            json!(["A", "B", "A"])
        );
        assert_eq!(run("profile_source_lines")["rows"][0]["line"], 7);
        p.samples[0].values[0] = -1;
        assert!(query(&p.encode_to_vec(), "profile_summary", None, 10).is_err());
        assert!(query(&[31, 139, 0], "profile_summary", None, 10).is_err());
    }
}
