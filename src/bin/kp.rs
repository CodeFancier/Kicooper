//! Text-only terminal client for the local Kiro CLI proxy.
use kicooper::cli_proxy::DEFAULT_MODEL;
use reqwest::{Client, Response, header};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    process::ExitCode,
    time::Duration,
};

const HELP: &str = r#"kp · Kicooper 本机文本客户端

  kp models               列出可用模型 ID
  kp check                仅检查本机 /v1/models 和密钥，不发起推理
  kp ask                  使用默认模型 kiro-default
  kp ask --model MODEL    使用指定模型
  kp --help               显示此帮助

先启动桌面代理，将临时密钥设为环境变量 KICOOPER_API_KEY。
默认连接 http://127.0.0.1:8337，可用 KICOOPER_CLI_PORT 指定本机端口。

kp ask 从标准输入读取 UTF-8 文本直到 EOF，随后通过本机代理发给 Kiro。
请勿输入密钥等敏感信息。回答会流式写入标准输出。
示例  printf '%s' '解释什么是递归' | kp ask

仅支持单轮文本，不支持工具调用，也不会启动 Codex 或 Claude Code。"#;

const LIMIT: usize = 1024 * 1024;
const INVALID_PORT: &str = "KICOOPER_CLI_PORT 必须是 1 到 65535 之间的端口号";
const INVALID_KEY: &str = "请用 Kicooper 当前的临时密钥设置 KICOOPER_API_KEY";
const INVALID_MODELS: &str = "模型列表无效，请确认端口对应 Kicooper";
const INVALID_STREAM: &str = "响应流格式异常，未收到完整回答";
const THROTTLED: &str = "请求受限，请稍后重试";
const TOO_LARGE: &str = "请求超过 1 MiB，请缩短输入";
const WRITE_ERROR: &str = "无法写入标准输出";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Models,
    Check,
    Ask(String),
}

fn valid_model(name: &str) -> bool {
    (1..=256).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_graphic())
}

fn parse(args: &[&str]) -> Result<Command> {
    match args {
        [] | ["--help" | "-h"] | ["ask" | "check" | "models", "--help" | "-h"] => Ok(Command::Help),
        ["models"] => Ok(Command::Models),
        ["check"] => Ok(Command::Check),
        ["ask"] => Ok(Command::Ask(DEFAULT_MODEL.into())),
        ["ask", "--model", id] if valid_model(id) && !id.starts_with('-') => {
            Ok(Command::Ask((*id).into()))
        }
        _ => Err("参数无效，请运行 kp --help 查看用法。提问内容须通过标准输入提供"),
    }
}

fn port(value: Option<&str>) -> Result<u16> {
    let value = value.unwrap_or("8337");
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID_PORT);
    }
    value
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or(INVALID_PORT)
}

struct Proxy {
    http: Client,
    base: String,
}

impl Proxy {
    fn new(port: u16, key: &str) -> Result<Self> {
        if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(INVALID_KEY);
        }
        let mut headers = header::HeaderMap::new();
        let mut auth =
            header::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| INVALID_KEY)?;
        auth.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, auth);
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(330))
            .build()
            .map_err(|_| "无法初始化本机连接")?;
        Ok(Self {
            http,
            base: format!("http://127.0.0.1:{port}/v1"),
        })
    }

    async fn models(&self) -> Result<Vec<String>> {
        let get = self
            .http
            .get(format!("{}/models", self.base))
            .timeout(Duration::from_secs(5));
        let mut response = send(get).await?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| INVALID_MODELS)? {
            if body.len() + chunk.len() > LIMIT {
                return Err(INVALID_MODELS);
            }
            body.extend_from_slice(&chunk);
        }
        let result: Value = serde_json::from_slice(&body).map_err(|_| INVALID_MODELS)?;
        let models = result["data"].as_array().ok_or(INVALID_MODELS)?;
        if models.is_empty() {
            return Err("代理未提供模型，请检查 Kiro CLI 的登录状态");
        }
        models
            .iter()
            .map(|item| {
                item["id"]
                    .as_str()
                    .filter(|s| valid_model(s))
                    .map(str::to_owned)
                    .ok_or(INVALID_MODELS)
            })
            .collect()
    }

    async fn ask(&self, model: &str, input: impl Read, out: &mut impl Write) -> Result<()> {
        let mut text = String::new();
        input
            .take((LIMIT + 1) as u64)
            .read_to_string(&mut text)
            .map_err(|_| "无法读取标准输入，请提供 UTF-8 文本")?;
        if text.len() > LIMIT {
            return Err(TOO_LARGE);
        }
        if text.trim().is_empty() || text.trim_start().starts_with('/') {
            return Err("请输入非空文本，不支持以 / 开头的 CLI 命令");
        }
        let body = serde_json::to_vec(&json!({"input":text,"model":model,"stream":true}))
            .map_err(|_| "无法编码提问内容")?;
        if body.len() > LIMIT {
            return Err(TOO_LARGE);
        }
        let post = self
            .http
            .post(format!("{}/responses", self.base))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream")
            .body(body);
        let mut response = send(post).await?;
        let mut stream = TextStream::default();
        while let Some(chunk) = response.chunk().await.map_err(|_| INVALID_STREAM)? {
            if stream.push(&chunk, out)? {
                return Ok(());
            }
        }
        Err("连接提前结束，回答可能不完整")
    }
}

// Never pass through an HTTP error body or echo a request, key or user-supplied argument.
async fn send(request: reqwest::RequestBuilder) -> Result<Response> {
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            "本机代理响应超时"
        } else {
            "无法连接本机代理，请检查代理是否已启动及 KICOOPER_CLI_PORT"
        }
    })?;
    match response.status().as_u16() {
        200 => Ok(response),
        300..=399 => Err("已拒绝本机代理的重定向，请核对端口"),
        400 | 422 => Err("请求无效，请用 kp models 检查模型 ID 和输入格式"),
        401 | 403 => Err(INVALID_KEY),
        413 => Err(TOO_LARGE),
        429 => Err(THROTTLED),
        502..=504 => Err("代理暂不可用，请检查 Kiro CLI 登录状态和代理面板"),
        _ => Err("本机请求失败，请检查代理端口和状态"),
    }
}

#[derive(Default)]
struct TextStream {
    line: Vec<u8>,
    data: Vec<u8>,
    wrote_text: bool,
}

impl TextStream {
    // A transport chunk can split a UTF-8 character or contain several SSE frames.
    fn push(&mut self, chunk: &[u8], out: &mut impl Write) -> Result<bool> {
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            // Completion frames repeat the full answer, potentially with JSON escaping.
            if self.line.len() + self.data.len() + part.len() > 32 * LIMIT {
                return Err(INVALID_STREAM);
            }
            self.line.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            let line = self.line.trim_ascii_end();
            if let Some(data) = line.strip_prefix(b"data:") {
                self.data.extend_from_slice(data);
                self.data.push(b'\n');
            } else if line.is_empty() && !self.data.is_empty() {
                let event: Value =
                    serde_json::from_slice(&self.data).map_err(|_| INVALID_STREAM)?;
                self.data.clear();
                match event["type"].as_str().ok_or(INVALID_STREAM)? {
                    "response.output_text.delta" => {
                        let delta = event["delta"].as_str().ok_or(INVALID_STREAM)?;
                        // Do not let model output drive terminal escape sequences.
                        let text: String = delta
                            .chars()
                            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                            .collect();
                        out.write_all(text.as_bytes())
                            .and_then(|_| out.flush())
                            .map_err(|_| WRITE_ERROR)?;
                        self.wrote_text |= !text.is_empty();
                    }
                    "response.completed" if self.wrote_text => return Ok(true),
                    "response.completed" => return Err("代理未返回文本"),
                    "response.incomplete" => return Err("回答已截断"),
                    "response.failed"
                        if event["response"]["error"]["code"] == "rate_limit_exceeded" =>
                    {
                        return Err(THROTTLED);
                    }
                    "response.failed" | "error" => return Err("生成失败，请检查 Kicooper 面板"),
                    "response.function_call_arguments.delta" => return Err("kp 不支持工具调用"),
                    _ => {}
                }
            }
            self.line.clear();
        }
        Ok(false)
    }
}

fn model_summary(models: &[String]) -> String {
    match models.iter().filter(|id| *id != DEFAULT_MODEL).count() {
        0 => "仅提供 CLI 默认模型".into(),
        n => format!("可选 {n} 个模型"),
    }
}

async fn run() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| "参数须为 UTF-8"))
        .collect::<Result<Vec<_>>>()?;
    let command = parse(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let mut out = io::stdout().lock();
    if command == Command::Help {
        return writeln!(out, "{HELP}").map_err(|_| WRITE_ERROR);
    }
    let setting = env::var_os("KICOOPER_CLI_PORT")
        .map(|v| v.into_string().map_err(|_| INVALID_PORT))
        .transpose()?;
    let proxy = Proxy::new(
        port(setting.as_deref())?,
        &env::var("KICOOPER_API_KEY").map_err(|_| INVALID_KEY)?,
    )?;
    match command {
        Command::Check => {
            let summary = model_summary(&proxy.models().await?);
            writeln!(
                out,
                "本机连接与密钥验证通过，{summary}。仅检查了 /v1/models，未验证推理。"
            )
            .map_err(|_| WRITE_ERROR)?;
            writeln!(
                out,
                "代理支持文本对话，不支持 Codex 和 Claude Code 的工具调用。"
            )
            .map_err(|_| WRITE_ERROR)
        }
        Command::Models => {
            writeln!(out, "{}", proxy.models().await?.join("\n")).map_err(|_| WRITE_ERROR)
        }
        Command::Ask(model) => {
            if io::stdin().is_terminal() {
                let eof = if cfg!(windows) {
                    "Ctrl+Z 后回车"
                } else {
                    "Ctrl+D"
                };
                eprintln!("输入的文本将发给 Kiro。请在新行按 {eof} 发送。");
            }
            proxy.ask(&model, io::stdin().lock(), &mut out).await?;
            if out.is_terminal() {
                writeln!(out).map_err(|_| WRITE_ERROR)?;
            }
            Ok(())
        }
        Command::Help => unreachable!(),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if let Err(message) = run().await {
        eprintln!("kp  {message}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_count_excludes_the_cli_default_alias() {
        let models = ["kiro-default".into(), "fast".into(), "auto".into()];
        assert_eq!(model_summary(&models), "可选 2 个模型");
        assert_eq!(model_summary(&models[..1]), "仅提供 CLI 默认模型");
    }

    #[test]
    fn command_and_port_never_accept_a_host_or_a_prompt_argument() {
        assert_eq!(parse(&["ask"]), Ok(Command::Ask("kiro-default".into())));
        assert_eq!(
            parse(&["ask", "--model", "fast"]),
            Ok(Command::Ask("fast".into()))
        );
        assert!(parse(&["ask", "private input"]).is_err());
        assert!(parse(&["ask", "--model", "--help"]).is_err());
        assert!(parse(&["codex"]).is_err());
        assert_eq!(port(None), Ok(8337));
        assert_eq!(port(Some("65535")), Ok(65535));
        for bad in ["", "0", "65536", "+123", "8337/path", "example.org:80"] {
            assert!(port(Some(bad)).is_err());
        }
    }

    #[test]
    fn streams_split_unicode_without_repeating_the_final_answer() {
        let mut stream = TextStream::default();
        let mut out = Vec::new();
        let delta = "event: response.output_text.delta\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"你好🙂\\u001b\"}\r\n\r\n";
        for byte in delta.as_bytes() {
            assert!(!stream.push(&[*byte], &mut out).unwrap());
        }
        assert_eq!(out, "你好🙂".as_bytes());
        let done = b"data: {\"type\":\"response.output_text.done\",\"text\":\"duplicate\"}\n\ndata: {\"type\":\"response.completed\"}\n\n";
        assert!(stream.push(done, &mut out).unwrap());
        assert_eq!(out, "你好🙂".as_bytes());
    }

    #[test]
    fn stream_rate_limits_use_a_safe_retry_message() {
        let mut out = Vec::new();
        let data = b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"private\"}}}\n\n";
        assert_eq!(TextStream::default().push(data, &mut out), Err(THROTTLED));
        assert!(out.is_empty());
    }

    #[test]
    fn failures_are_not_echoed_or_reported_as_success() {
        for kind in [
            "response.failed",
            "response.incomplete",
            "error",
            "response.function_call_arguments.delta",
        ] {
            let event = format!("data: {}\n\n", json!({"type":kind,"error":"private"}));
            let mut out = Vec::new();
            let err = TextStream::default()
                .push(event.as_bytes(), &mut out)
                .unwrap_err();
            assert!(!err.contains("private"));
            assert!(out.is_empty());
        }
    }

    #[tokio::test]
    async fn loopback_mock_accepts_one_text_turn_and_denies_redirects() {
        use axum::{
            Json, Router,
            http::HeaderMap,
            response::Redirect,
            routing::{get, post},
        };

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new()
            .route("/v1/models", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Bearer fake");
                Json(json!({"data":[{"id":"kiro-default"},{"id":"fast"}]}))
            }))
            .route("/v1/responses", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Bearer fake");
                assert_eq!(body, json!({"input":"hello","model":"fast","stream":true}));
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"answer\"}\n\ndata: {\"type\":\"response.completed\"}\n\n"
            }))
            .route("/redirect", get(|| async { Redirect::temporary("/v1/models") }));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let proxy = Proxy::new(port, "fake").unwrap();
        assert_eq!(proxy.models().await.unwrap(), ["kiro-default", "fast"]);
        let mut out = Vec::new();
        proxy.ask("fast", &b"hello"[..], &mut out).await.unwrap();
        assert_eq!(out, b"answer");
        let redirect = proxy.http.get(format!("http://127.0.0.1:{port}/redirect"));
        assert!(send(redirect).await.unwrap_err().contains("重定向"));
        task.abort();
    }
}
