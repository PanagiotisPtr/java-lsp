//! Single build-model snapshot over BSP. This is only called after workspace trust.
use crate::{
    Result,
    import::{Model, SourceSet},
};
use lsp_server::{Message, Notification, Request, Response};
use serde_json::{Value, json};
use std::{
    fs,
    io::BufReader,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

struct Client {
    child: Child,
    rx: Receiver<Message>,
    next: i32,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Client {
    fn start(root: &Path, offline: bool) -> Result<Self> {
        let file = root.join(".bsp/sbt.json");
        let mut command = if file.is_file() {
            let desc: Value = serde_json::from_slice(&fs::read(file)?)?;
            let argv: Vec<String> = serde_json::from_value(desc["argv"].clone())?;
            let mut cmd = Command::new(argv.first().ok_or("No BSP command")?);
            cmd.args(&argv[1..]);
            cmd
        } else {
            let mut cmd = super::import::Build::Sbt.tool(root, offline);
            cmd.arg("-bsp");
            cmd
        };
        if offline {
            command.env("COURSIER_MODE", "offline");
        }
        let mut child = command
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut reader = BufReader::new(child.stdout.take().ok_or("BSP stdout missing")?);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(message)) = Message::read(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, rx, next: 0 })
    }
    fn send(&mut self, msg: Message) -> Result<()> {
        msg.write(self.child.stdin.as_mut().ok_or("BSP stdin missing")?)?;
        Ok(())
    }
    fn notify(&mut self, method: &str) -> Result<()> {
        self.send(Notification::new(method.into(), json!({})).into())
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        self.send(Request::new(self.next.into(), method.into(), params).into())?;
        let until = std::time::Instant::now() + Duration::from_secs(90);
        loop {
            let time = until.saturating_duration_since(std::time::Instant::now());
            if time.is_zero() {
                return Err("BSP response timeout".into());
            }
            match self.rx.recv_timeout(time)? {
                Message::Response(r) if r.id == self.next.into() => {
                    if r.error.is_some() {
                        return Err(format!("BSP failed: {method}").into());
                    }
                    return Ok(r.result.unwrap_or(Value::Null));
                }
                Message::Request(r) => {
                    self.send(Response::new_err(r.id, -32601, "Unsupported request".into()).into())?
                }
                _ => (),
            }
        }
    }
}

fn initialize(root: &Path, offline: bool) -> Result<(Client, Value)> {
    let mut client = Client::start(root, offline)?;
    let uri = url::Url::from_directory_path(root).map_err(|_| "Invalid BSP root")?;
    let init = client.request(
        "build/initialize",
        json!({
            "displayName":"java-lsp","version":env!("CARGO_PKG_VERSION"),"bspVersion":"2.1.0",
            "rootUri":uri.as_str(),"capabilities":{"languageIds":["java","scala"]}
        }),
    )?;
    client.notify("build/initialized")?;
    Ok((client, init))
}

pub fn sources(root: &Path, target: &str) -> Result<()> {
    let (mut client, _) = initialize(root, false)?;
    client.request(
        "buildTarget/dependencySources",
        json!({"targets":[{"uri":target}]}),
    )?;
    let _ = client.request("build/shutdown", json!({}));
    let _ = client.notify("build/exit");
    Ok(())
}
// sbt 1.x exposes a javac BSP task but does not route the standard
// buildTarget/javacOptions request. Only forward plain file URI arguments.
fn sbt_javac(ids: &[Value]) -> Option<String> {
    let mut command = String::from("bspBuildTargetJavacOptions");
    for id in ids {
        let uri = id["uri"].as_str()?;
        if !uri.starts_with("file:/")
            || !uri
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/:#._%+-~".contains(&c))
        {
            return None;
        }
        command.push(' ');
        command.push_str(uri);
    }
    Some(command)
}

fn row<'a>(options: &'a Value, target: &Value) -> Option<&'a Value> {
    options["items"]
        .as_array()?
        .iter()
        .find(|r| r["target"] == *target && r["classpath"].is_array())
}

pub fn import(root: &Path, offline: bool) -> Result<Model> {
    let (mut client, init) = initialize(root, offline)?;
    let projects = client.request("workspace/buildTargets", json!({}))?;
    let ids = projects["targets"]
        .as_array()
        .ok_or("No targets")?
        .iter()
        .filter(|t| {
            t["languageIds"]
                .as_array()
                .is_some_and(|langs| langs.iter().any(|l| l == "scala" || l == "java"))
        })
        .map(|t| t["id"].clone())
        .collect::<Vec<_>>();
    let params = json!({"targets":ids});
    let sources = client.request("buildTarget/sources", params.clone())?;
    let java = if init["displayName"] == "sbt"
        && init["version"]
            .as_str()
            .is_some_and(|v| v.starts_with("1."))
    {
        sbt_javac(&ids).and_then(|command| {
            client
                .request("sbt/exec", json!({"commandLine":command}))
                .ok()
        })
    } else if init["capabilities"]["compileProvider"]["languageIds"]
        .as_array()
        .is_some_and(|langs| langs.iter().any(|id| id == "java"))
    {
        client
            .request("buildTarget/javacOptions", params.clone())
            .ok()
    } else {
        None
    };
    let java = java.unwrap_or_default();
    let mut fallback = Value::Null;
    let items = sources["items"].as_array().ok_or("No BSP sources")?;
    if items.iter().any(|s| row(&java, &s["target"]).is_none()) {
        let method = if init["capabilities"]["jvmCompileClasspathProvider"] == true {
            "buildTarget/jvmCompileClasspath"
        } else {
            "buildTarget/scalacOptions"
        };
        fallback = client.request(method, params)?;
    }
    let mut model = vec![];
    for item in items {
        let javac = row(&java, &item["target"]);
        let Some(row) = javac.or_else(|| row(&fallback, &item["target"])) else {
            continue;
        };
        let roots = item["sources"]
            .as_array()
            .ok_or("Missing source items")?
            .iter()
            .filter_map(|s| crate::file_path(s["uri"].as_str()?))
            .collect::<Vec<_>>();
        let cp = row["classpath"]
            .as_array()
            .ok_or("Missing classpath")?
            .iter()
            .filter_map(|s| crate::file_path(s.as_str()?))
            .collect();
        if !roots.is_empty() {
            let tgt = projects["targets"]
                .as_array()
                .and_then(|ts| ts.iter().find(|t| t["id"] == item["target"]));
            let base = tgt
                .and_then(|t| crate::file_path(t["baseDirectory"].as_str()?))
                .unwrap_or_else(|| root.into());
            let mut set = SourceSet {
                id: item["target"]["uri"].as_str().unwrap_or("").into(),
                dir: base,
                roots,
                classpath: cp,
                scope: if tgt.is_some_and(|t| {
                    t["tags"]
                        .as_array()
                        .is_some_and(|tags| tags.iter().any(|tag| tag == "test"))
                }) {
                    "test".into()
                } else {
                    "main".into()
                },
                ..SourceSet::default()
            };
            if let Some(row) = javac {
                let args: Vec<_> = row["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                set.release = crate::import::javac_release(&args);
                set.preview = args.contains(&"--enable-preview");
            }
            if let Some(t) = tgt {
                set.deps = t["dependencies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d["uri"].as_str().map(str::to_owned))
                    .collect();
                set.scala = t["data"]["scalaVersion"].as_str().map(str::to_owned);
                set.jdk = t["data"]["jvmBuildTarget"]["javaHome"]
                    .as_str()
                    .or_else(|| t["data"]["javaHome"].as_str())
                    .and_then(crate::file_path);
            }
            if let Some(dst) = row["classDirectory"].as_str().and_then(crate::file_path) {
                set.outputs.push(dst)
            }
            model.push(set)
        }
    }
    let _ = client.request("build/shutdown", json!({}));
    let _ = client.notify("build/exit");
    if model.is_empty() {
        return Err("Empty BSP import".into());
    }
    Ok(model)
}

#[test]
fn sbt_command_accepts_only_file_uris_without_command_delimiters() {
    let uri = "file:/work/my%20project/#lib/Compile";
    assert_eq!(
        sbt_javac(&[json!({"uri":uri})]),
        Some(format!("bspBuildTargetJavacOptions {uri}"))
    );
    for invalid in [";reload", " next", "\ncommand", "\t", " | other"] {
        assert!(sbt_javac(&[json!({"uri":format!("{uri}{invalid}")})]).is_none());
    }
}
