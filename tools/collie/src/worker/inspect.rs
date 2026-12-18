//! Explicit checks on a short-lived, read-only connection. Never return raw
//! resume records or client principals to the UI (both can contain secrets).
use super::*;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    Unknown,
    Empty,
    Untrusted,
    Trusted,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    pub process: String,
}

#[derive(Debug)]
pub struct Details {
    pub owner: Option<String>,
    pub recovery: Recovery,
    pub ports: Option<Vec<Listener>>,
}

fn recovery(value: &Value) -> Recovery {
    let Some(records) = value["records"].as_array() else {
        return Recovery::Unknown;
    };
    if records.is_empty() {
        return Recovery::Empty;
    }
    let mut chosen = records.iter().filter(|r| r["chosen"] == true);
    match (chosen.next(), chosen.next()) {
        (Some(r), None)
            if r["trusted"] == true
                && r["untrusted_reason"].is_null()
                && r["command"][0].as_str().is_some_and(|s| !s.is_empty()) =>
        {
            Recovery::Trusted
        }
        _ => Recovery::Untrusted,
    }
}

fn display(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(36)
        .collect()
}

fn owner(size: &Value, clients: &Value) -> Option<String> {
    let id = size["owner"].as_str()?;
    let client = clients["clients"]
        .as_array()?
        .iter()
        .find(|c| c["client_id"] == id)?;
    let info = &client["info"];
    let parts = [
        display(&client["label"]),
        display(&info["name"]),
        display(&info["platform"]),
    ];
    let name = parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    (!name.is_empty()).then_some(name)
}

pub(super) fn listeners(value: &Value) -> Option<Vec<Listener>> {
    if value["status"] != "ok" {
        return None;
    }
    let mut result = Vec::new();
    for item in value["ports"].as_array()? {
        if item["protocol"] != "tcp"
            || !matches!(item["address"].as_str(), Some("127.0.0.1" | "0.0.0.0"))
        {
            continue;
        }
        let Some(port) = item["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n != 0)
        else {
            continue;
        };
        if result.iter().any(|l: &Listener| l.port == port) {
            continue;
        }
        let process = value["processes"]
            .as_array()
            .and_then(|ps| {
                ps.iter()
                    .find(|p| item["pid"].is_u64() && p["pid"] == item["pid"])
            })
            .map(|p| display(&p["name"]))
            .unwrap_or_default();
        result.push(Listener { port, process });
    }
    result.sort_by_key(|l| l.port);
    Some(result)
}

pub(super) async fn read(endpoint: &Endpoint, target: &Target) -> Result<Details> {
    let mut backend = Backend::connect_reader(endpoint).await?;
    backend.attach(&target.session).await?;
    let args = json!({"session_id":target.session,"block_id":target.block,"args":{}});
    let results = backend
        .control
        .independent_batch(vec![
            ("com.superlogical.terminal.size", args.clone()),
            ("client.list", json!({})),
            (
                "com.superlogical.terminal.program_resume_records",
                args.clone(),
            ),
            ("com.superlogical.terminal.ports", args),
        ])
        .await?;
    let mut values = results.into_iter().map(|v| v.unwrap_or_default());
    let size = values.next().unwrap_or_default();
    Ok(Details {
        owner: owner(&size, &values.next().unwrap_or_default()),
        recovery: recovery(&values.next().unwrap_or_default()),
        ports: listeners(&values.next().unwrap_or_default()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_chosen_trusted_resume_counts() {
        let mut record = json!({"command":["agent","private"],"trusted":true,"chosen":true});
        assert_eq!(recovery(&json!({"records":[record]})), Recovery::Trusted);
        for key in ["trusted", "chosen"] {
            record[key] = json!(false);
            assert_eq!(recovery(&json!({"records":[record]})), Recovery::Untrusted);
            record[key] = json!(true);
        }
        assert_eq!(recovery(&json!({"records":[]})), Recovery::Empty);
        assert_eq!(recovery(&Value::Null), Recovery::Unknown);
    }
    #[test]
    fn ports_and_owner_are_scoped() {
        let value = json!({"status":"ok","ports":[{"protocol":"tcp","address":"127.0.0.1","pid":9,"port":3000},{"protocol":"tcp","address":"10.0.0.3","port":22}],"processes":[{"name":"node","pid":9}]});
        assert_eq!(
            listeners(&value).unwrap(),
            vec![Listener {
                port: 3000,
                process: "node".into()
            }]
        );
        let clients =
            json!({"clients":[{"client_id":"a","info":{"name":"Collie","platform":"android"}}]});
        assert_eq!(
            owner(&json!({"owner":"a"}), &clients).as_deref(),
            Some("Collie · android")
        );
        assert_eq!(owner(&json!({"owner":"b"}), &clients), None);
    }
}
