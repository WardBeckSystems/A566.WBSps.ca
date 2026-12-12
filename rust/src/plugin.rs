// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The A566 rack plugs in /api/a566 and the signal path of its four buses.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct A566Plugin;

impl Plugin for A566Plugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "a566"
    }

    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/a566" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/a566" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the automatic mixer into the host.
pub fn plug() {
    wbs_plugin::register(&A566Plugin);
    wbs_plugin::path::provide(hop);
    wbs_plugin::params::declare(params());
    // the rack receives and transmits once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of an A566 BUS (wbs_plugin::path): every input assigned to it, with its group and weight.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let bus = (0..crate::BUSES).find(|&j| crate::bus_flow(j) == flow)?;
    let st = crate::status();
    let mut h = Hop::new();
    let mut parts = Vec::new();
    for c in st["channels"].as_array()? {
        let f = c["flow"].as_str().unwrap_or("");
        let mode = if c["mute"].as_bool().unwrap_or(false) { "off" } else if c["auto"].as_bool().unwrap_or(true) { "auto" } else { "man" };
        let group = c["group"].as_str().unwrap_or("A");
        let on = c["buses"].as_array().and_then(|a| a.get(bus)).and_then(serde_json::Value::as_bool).unwrap_or(false);
        if f.is_empty() || mode == "off" || !on {
            continue;
        }
        h = h.flow(f.to_string());
        let name = c["name"].as_str().unwrap_or("");
        let sens = c["sens_db"].as_f64().unwrap_or(0.0);
        parts.push(if mode == "man" {
            format!("{name}: SENSITIVITY {sens:+.1} dB, MAN (unity)")
        } else {
            if group == "X" {
                format!("{name}: SENSITIVITY {sens:+.1} dB, DUCKER {:+.1} dB under speech", c["duck_db"].as_f64().unwrap_or(0.0))
            } else {
                format!("{name}: SENSITIVITY {sens:+.1} dB, AUTO group {group} weight {:+.1} dB", c["weight_db"].as_f64().unwrap_or(0.0))
            }
        });
    }
    if parts.is_empty() {
        return Some(h.step(format!("A566 BUS {}: no input", bus + 1)));
    }
    let out = st["buses"][bus]["out_db"].as_f64().unwrap_or(0.0);
    Some(h.step(parts.join("; ")).step(format!(
        "Gain-shared per group (gᵢ = wᵢLᵢ / ΣwL{}), OUTPUT {}, onto A566 BUS {}",
        if st["hold"].as_bool().unwrap_or(true) { ", LAST MIC HOLD" } else { "" },
        if out <= crate::OUT_RANGE[0] { "OFF".to_string() } else { format!("{out:+.1} dB") },
        bus + 1
    )))
}

/// The A566 automixer's parameters, for the registry (wbs_plugin::params: IS-07, IS-12, the API card, LOGIC): each
/// input (a566/<n>/…, its BUS keys a566/<n>/bus/<k>), each bus OUTPUT (a566/bus/<k>/level) and HOLD.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    const M: &str = "a566";
    const A: &str = "/api/a566";
    let mut v = vec![Param::boolean(M, "a566/hold", "A566 · HOLD").read(A, "/hold").write(A, r#"{"hold": $v}"#).on_air()];
    for (i, name) in crate::NAMES.iter().enumerate() {
        let n = i + 1;
        let (p, l, r) = (format!("a566/{n}"), format!("A566 {name}"), format!("/channels/{i}"));
        let ch = |key: &str| format!(r#"{{"ch": {n}, "{key}": $v}}"#);
        v.push(Param::number(M, format!("{p}/sens"), format!("{l} · SENSITIVITY"), crate::SENS_RANGE[0], crate::SENS_RANGE[1], "dB", 0.1).read(A, format!("{r}/sens_db")).write(A, ch("sens_db")));
        v.push(Param::number(M, format!("{p}/weight"), format!("{l} · WEIGHT"), crate::WEIGHT_RANGE[0], crate::WEIGHT_RANGE[1], "dB", 0.1).read(A, format!("{r}/weight_db")).write(A, ch("weight_db")).on_air());
        v.push(Param::number(M, format!("{p}/focus"), format!("{l} · FOCUS"), 0.0, 1.0, "", 0.01).read(A, format!("{r}/focus")).write(A, ch("focus")));
        v.push(Param::number(M, format!("{p}/duck"), format!("{l} · DUCK"), crate::DUCK_RANGE[0], crate::DUCK_RANGE[1], "dB", 0.5).read(A, format!("{r}/duck_db")).write(A, ch("duck_db")).on_air());
        v.push(Param::boolean(M, format!("{p}/mute"), format!("{l} · MUTE")).read(A, format!("{r}/mute")).write(A, ch("mute")).on_air());
        v.push(Param::boolean(M, format!("{p}/auto"), format!("{l} · AUTO")).read(A, format!("{r}/auto")).write(A, ch("auto")).on_air());
        v.push(Param::options(M, format!("{p}/group"), format!("{l} · GROUP"), &crate::GROUPS).read(A, format!("{r}/group")).write(A, ch("group")).on_air());
        v.push(Param::text(M, format!("{p}/input"), format!("{l} · INPUT")).read(A, format!("{r}/flow")).write(A, ch("flow")).on_air());
        for k in 1..=crate::BUSES {
            v.push(Param::boolean(M, format!("{p}/bus/{k}"), format!("{l} · BUS {k}")).read(A, format!("{r}/buses/{}", k - 1)).write(A, format!(r#"{{"ch": {n}, "buses": {{"{k}": $v}}}}"#)).on_air());
        }
    }
    for k in 1..=crate::BUSES {
        v.push(Param::number(M, format!("a566/bus/{k}/level"), format!("A566 BUS {k} · OUTPUT"), crate::OUT_RANGE[0], crate::OUT_RANGE[1], "dB", 0.1)
            .read(A, format!("/buses/{}/out_db", k - 1)).write(A, format!(r#"{{"bus": {k}, "out_db": $v}}"#)).on_air());
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_parameter_reads_a_value_and_its_body_parses() {
        let st = crate::status();
        for p in super::params() {
            let (_, ptr) = p.get.as_ref().unwrap();
            assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            let probe = match &p.kind {
                wbs_plugin::params::Kind::Enum(o) => serde_json::json!(o[0]),
                wbs_plugin::params::Kind::Text => serde_json::json!(""),
                _ => serde_json::json!(0),
            };
            p.body(&probe).unwrap_or_else(|e| panic!("{e}"));
        }
    }
}
