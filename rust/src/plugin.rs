// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The A566 rack plugs in /api/a566 and the signal path of its four buses.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct A566Plugin;

impl Plugin for A566Plugin {
    fn name(&self) -> &'static str {
        "a566"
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
