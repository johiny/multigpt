use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::Duration,
};
use serde_json::{json, Value};

pub fn spawn(home: &Path) -> Result<Child, String> {
    let root = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        .ok_or("missing_cli")?.join("OpenAI/Codex/bin");
    let exe = std::fs::read_dir(root).map_err(|_| "missing_cli")?
        .flatten().map(|e| e.path().join("codex.exe"))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .ok_or("missing_cli")?;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg("app-server").current_dir(&home)
        .env("CODEX_HOME", &home)
        .env_remove("OPENAI_API_KEY").env_remove("CODEX_API_KEY")
        .env_remove("OPENAI_BASE_URL")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|_| "missing_cli".into())
}

pub struct Server {
    child: Child,
    input: ChildStdin,
    replies: mpsc::Receiver<Value>,
    seq: u64,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    pub fn start(home: &Path) -> Result<Self, String> {
        let mut child = spawn(home)?;
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if v.get("id").is_some() && tx.send(v).is_err() { break; }
            }
        });
        let mut server = Self { child, input, replies, seq: 0 };
        server.call("initialize", json!({
            "clientInfo":{"name":"multigpt","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }))?;
        server.send(json!({"method":"initialized"}))?;
        Ok(server)
    }

    fn send(&mut self, message: Value) -> Result<(), String> {
        writeln!(self.input, "{message}").map_err(|_| "server".into())
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.seq += 1;
        self.send(json!({"id":self.seq, "method":method, "params":params}))?;
        let reply = self.replies.recv_timeout(Duration::from_secs(30)).map_err(|_| "timeout")?;
        if reply["id"].as_u64() != Some(self.seq) || reply.get("result").is_none() {
            return Err(method.to_owned());
        }
        Ok(reply["result"].clone())
    }

    pub fn pages(&mut self, method: &str, mut params: Value) -> Result<Vec<Value>, String> {
        let mut all = Vec::new();
        loop {
            let mut reply = self.call(method, params.clone())?;
            let data = reply["data"].as_array_mut().ok_or("schema")?;
            all.append(data);
            if reply["nextCursor"].is_null() { break; }
            if reply["nextCursor"] == params["cursor"] { return Err("cursor".into()); }
            params["cursor"] = reply["nextCursor"].take();
        }
        Ok(all)
    }
}
