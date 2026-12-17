//! Questions asked to the WLED controller over HTTP (SPEC §5).

use {
    serde_json::{Value, json},
    std::time::Duration,
};

#[derive(Debug, PartialEq)]
pub struct Report {
    pub name: String,
    pub version: String,
    pub leds: u64,
    /// WLED ignores every LED beyond its main segment.
    pub main_segment_only: bool,
    /// WLED accepts realtime packets at all.
    pub realtime: bool,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .max_redirects(0)
        .build()
        .into()
}

fn url(host: &str, path: &str) -> String {
    // A bare IPv6 address needs brackets; "host:port" does not.
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("http://[{host}]{path}")
    } else {
        format!("http://{host}{path}")
    }
}

fn get(host: &str, path: &str) -> Result<Value, String> {
    let request = || {
        agent()
            .get(url(host, path))
            .call()
            .and_then(|mut r| r.body_mut().read_to_string())
    };
    // An ESP32 on Wi-Fi misses a request now and then.
    let text = request()
        .or_else(|_| request())
        .map_err(|e| format!("no answer from {host}: {e}"))?;
    serde_json::from_str(&text).map_err(|_| format!("{host} answers, but it is not WLED"))
}

pub fn test(host: &str) -> Result<Report, String> {
    let info = get(host, "/json/info")?;
    let version = info["ver"]
        .as_str()
        .ok_or_else(|| format!("{host} answers, but it is not WLED"))?;
    // Unreadable when WLED is locked with a PIN: then nothing is flagged.
    let live = get(host, "/json/cfg")
        .map(|c| c["if"]["live"].clone())
        .unwrap_or_default();
    Ok(Report {
        name: info["name"].as_str().unwrap_or("WLED").into(),
        version: version.into(),
        leds: info["leds"]["count"].as_u64().unwrap_or(0),
        main_segment_only: live["mso"].as_bool().unwrap_or(false),
        realtime: live["en"].as_bool().unwrap_or(true),
    })
}

/// The partial config that lets realtime packets reach the whole strip.
///
/// WLED resets some settings that are absent from a partial update, so they
/// are sent back as they are. It may also release I2C and SPI pins in use:
/// nothing safe can be sent then.
fn whole_strip_update(current: &Value) -> Result<Value, String> {
    let pins = &current["hw"]["if"];
    let in_use = [&pins["i2c-pin"], &pins["spi-pin"]]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .any(|pin| pin.as_i64().unwrap_or(-1) >= 0);
    if in_use {
        return Err(
            "this controller uses I2C or SPI pins, change the option in WLED: \
             Config, Sync Interfaces, Realtime, “Use main segment only”"
                .into(),
        );
    }
    let mut update = json!({ "if": { "live": { "mso": false, "en": true } } });
    if let Some(gamma) = current["light"].get("gc") {
        update["light"] = json!({ "gc": gamma });
    }
    if let Some(remotes) = current["nw"].get("linked_remote") {
        update["nw"] = json!({ "linked_remote": remotes });
    }
    Ok(update)
}

pub fn use_whole_strip(host: &str) -> Result<(), String> {
    let update = whole_strip_update(&get(host, "/json/cfg")?)?;
    agent()
        .post(url(host, "/json/cfg"))
        .header("Content-Type", "application/json")
        .send(update.to_string())
        .map_err(|e| format!("{host} refused the change: {e}"))?;
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use {
        super::*,
        std::{
            sync::{Arc, Mutex},
            thread,
        },
    };

    /// A controller that answers like WLED 16 and records what it is sent.
    pub fn fake_wled(config: Value) -> (String, Arc<Mutex<Vec<Value>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let host = server.server_addr().to_string();
        let received = Arc::new(Mutex::new(Vec::new()));
        let log = received.clone();
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                if !body.is_empty() {
                    log.lock()
                        .unwrap()
                        .push(serde_json::from_str(&body).unwrap());
                }
                let answer = match request.url() {
                    "/json/info" => {
                        json!({ "ver": "16.0.1", "name": "TV", "leds": { "count": 444 } })
                    },
                    _ => config.clone(),
                };
                let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
            }
        });
        (host, received)
    }

    #[test]
    fn the_main_segment_option_is_detected() {
        let (host, _) = fake_wled(json!({ "if": { "live": { "en": true, "mso": true } } }));
        let report = test(&host).unwrap();
        assert_eq!(report.leds, 444);
        assert_eq!(report.version, "16.0.1");
        assert!(report.main_segment_only && report.realtime);
    }

    #[test]
    fn other_servers_are_not_wled() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let host = server.server_addr().to_string();
        thread::spawn(move || {
            for request in server.incoming_requests() {
                let _ = request.respond(tiny_http::Response::from_string("<html>"));
            }
        });
        assert!(test(&host).unwrap_err().contains("not WLED"));
        assert!(test("127.0.0.1:1").unwrap_err().contains("no answer"));
    }

    #[test]
    fn the_fix_sends_back_what_a_partial_update_resets() {
        let gamma = json!({ "bri": 1, "col": 2.8, "val": 2.8 });
        let (host, received) = fake_wled(json!({
            "if": { "live": { "mso": true } },
            "light": { "gc": gamma, "tr": { "dur": 7 } },
            "nw": { "linked_remote": ["abc"], "ins": [{ "ssid": "home" }] },
            "hw": { "if": { "i2c-pin": [-1, -1], "spi-pin": [-1, -1, -1] } },
        }));
        use_whole_strip(&host).unwrap();
        assert_eq!(
            received.lock().unwrap()[..],
            [json!({
                "if": { "live": { "mso": false, "en": true } },
                "light": { "gc": gamma },
                "nw": { "linked_remote": ["abc"] },
            })]
        );
    }

    #[test]
    fn the_fix_refuses_to_touch_pins_in_use() {
        let (host, received) = fake_wled(json!({ "hw": { "if": { "i2c-pin": [21, 22] } } }));
        assert!(use_whole_strip(&host).unwrap_err().contains("I2C"));
        assert!(received.lock().unwrap().is_empty());
    }
}
