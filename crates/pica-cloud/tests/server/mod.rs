//! A loopback HTTPS service standing in for every host of a cloud library.
//!
//! The crate reaches it the way it would reach any network with its own proxy and
//! certificate authority: `HTTPS_PROXY` and `SSL_CERT_FILE`. TLS is real on both sides.
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivateKeyDer};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::Arc,
};

pub struct Request {
    #[allow(dead_code)] // Not everyone looks at it.
    pub method: String,
    pub url: String,
    /// Names are in lower case.
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}
impl Request {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }
    #[allow(dead_code)] // Not everyone asks in text.
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap_or("")
    }
}

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// Close the connection after this many bytes of the body.
    pub cut: Option<usize>,
}
impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            cut: None,
        }
    }
    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// Answers a request, or closes the connection without an answer.
type Handler = dyn Fn(&Request) -> Option<Reply> + Send + Sync;

/// Sends this process's requests to `handler`. It changes the environment, so each
/// test file that uses it has a single test.
pub fn start(folder: &Path, handler: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (authority, pem) = Authority::new();
    let path = folder.join("authority.pem");
    fs::write(&path, pem).unwrap();
    let shared: Arc<(Authority, Box<Handler>)> = Arc::new((authority, Box::new(handler)));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let shared = shared.clone();
            std::thread::spawn(move || serve(stream, &shared.0, &shared.1));
        }
    });
    for name in [
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        // SAFETY: nothing else runs yet that could look at them.
        unsafe { env::remove_var(name) };
    }
    // SAFETY: as above.
    unsafe {
        env::set_var("HTTPS_PROXY", format!("http://{address}"));
        env::set_var("SSL_CERT_FILE", &path);
    }
}
struct Authority(Issuer<'static, KeyPair>);
impl Authority {
    fn new() -> (Self, String) {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let pem = params.self_signed(&key).unwrap().pem();
        (Self(Issuer::new(params, key)), pem)
    }
    fn config(&self, host: &str) -> Arc<ServerConfig> {
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new(vec![host.to_owned()]).unwrap();
        let certificate = params.signed_by(&key, &self.0).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )
            .unwrap();
        Arc::new(config)
    }
}

fn head(input: &mut impl BufRead) -> io::Result<Option<(String, BTreeMap<String, String>)>> {
    let mut first = String::new();
    if input.read_line(&mut first)? == 0 {
        return Ok(None);
    }
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        input.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            return Ok(Some((first, headers)));
        };
        headers.insert(name.to_lowercase(), value.to_owned());
    }
}

fn serve(stream: TcpStream, authority: &Authority, handler: &Handler) -> Option<()> {
    let mut input = BufReader::new(stream);
    let (first, _) = head(&mut input).ok()??;
    let host = first
        .strip_prefix("CONNECT ")?
        .split(':')
        .next()?
        .to_owned();
    let mut stream = input.into_inner();
    stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").ok()?;
    let tls = ServerConnection::new(authority.config(&host)).ok()?;
    let mut input = BufReader::new(StreamOwned::new(tls, stream));
    while let Some((first, headers)) = head(&mut input).ok()? {
        let mut words = first.split(' ');
        let method = words.next()?.to_owned();
        let url = format!("https://{host}{}", words.next()?);
        assert_eq!(headers["host"], host);
        let length = headers
            .get("content-length")
            .map_or(0, |n| n.parse().unwrap());
        let mut body = vec![0; length];
        input.read_exact(&mut body).ok()?;
        let request = Request {
            method,
            url,
            headers,
            body,
        };
        let reply = handler(&request)?;
        let mut text = format!(
            "HTTP/1.1 {} Test\r\nContent-Length: {}\r\n",
            reply.status,
            reply.body.len()
        );
        for (name, value) in reply.headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        let output = input.get_mut();
        output.write_all(format!("{text}\r\n").as_bytes()).ok()?;
        let end = reply.cut.unwrap_or(reply.body.len());
        output.write_all(&reply.body[..end]).ok()?;
        output.flush().ok()?;
        reply.cut.is_none().then_some(())?;
    }
    Some(())
}
