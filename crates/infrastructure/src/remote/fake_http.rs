//! Faux serveur HTTP pour les tests (Bandcamp, Jamendo…) : serveur tiny_http sur `127.0.0.1:0`, table de routes
//! `(méthode, chemin)` → réponse, et journal des requêtes reçues.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Response, Server};

/// Requête reçue, telle que vue par une route.
#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    /// Chaîne de requête brute (sans le `?`), vide s'il n'y en a pas.
    pub query: String,
    pub body: String,
    pub cookie: Option<String>,
    /// En-tête `Range`, s'il y en a un.
    pub range: Option<String>,
}

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub content_type: &'static str,
    pub location: Option<String>,
    /// En-têtes supplémentaires (ex. `Content-Disposition`).
    pub headers: Vec<(String, String)>,
}

impl Reply {
    pub fn html(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            body: body.into().into_bytes(),
            content_type: "text/html",
            location: None,
            headers: Vec::new(),
        }
    }

    pub fn json(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            body: body.into().into_bytes(),
            content_type: "application/json",
            location: None,
            headers: Vec::new(),
        }
    }

    /// Fichier binaire (ZIP, audio) avec son type.
    pub fn bytes(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            body,
            content_type,
            location: None,
            headers: Vec::new(),
        }
    }

    /// Redirection 302 vers `location`.
    pub fn redirect(location: impl Into<String>) -> Self {
        Self {
            status: 302,
            body: Vec::new(),
            content_type: "text/html",
            location: Some(location.into()),
            headers: Vec::new(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Même réponse avec un autre statut (ex. 206).
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn status(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into().into_bytes(),
            content_type: "text/html",
            location: None,
            headers: Vec::new(),
        }
    }
}

type Handler = Box<dyn Fn(&Req) -> Reply + Send + Sync>;
type Routes = HashMap<(String, String), Handler>;

pub struct Fake {
    /// `http://127.0.0.1:<port>`
    pub base: String,
    log: Arc<Mutex<Vec<Req>>>,
    routes: Arc<Mutex<Routes>>,
    server: Arc<Server>,
}

impl Fake {
    pub fn start() -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let base = format!("http://{}", server.server_addr().to_ip().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let routes: Arc<Mutex<Routes>> = Arc::new(Mutex::new(HashMap::new()));
        let (s, l, r) = (server.clone(), log.clone(), routes.clone());
        std::thread::spawn(move || {
            for mut request in s.incoming_requests() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let req = Req {
                    method: request.method().to_string(),
                    path: request.url().split('?').next().unwrap_or("").to_string(),
                    query: request
                        .url()
                        .split_once('?')
                        .map_or("", |(_, q)| q)
                        .to_string(),
                    body,
                    cookie: request
                        .headers()
                        .iter()
                        .find(|h| h.field.equiv("Cookie"))
                        .map(|h| h.value.to_string()),
                    range: request
                        .headers()
                        .iter()
                        .find(|h| h.field.equiv("Range"))
                        .map(|h| h.value.to_string()),
                };
                l.lock().unwrap().push(req.clone());
                let reply = match r
                    .lock()
                    .unwrap()
                    .get(&(req.method.clone(), req.path.clone()))
                {
                    Some(h) => h(&req),
                    None => Reply::status(404, "not found"),
                };
                let ct = Header::from_bytes("Content-Type", reply.content_type).unwrap();
                let mut response = Response::from_data(reply.body)
                    .with_status_code(reply.status)
                    .with_header(ct)
                    // toujours un Content-Length, comme Bandcamp
                    .with_chunked_threshold(usize::MAX);
                if let Some(loc) = reply.location {
                    response = response.with_header(Header::from_bytes("Location", loc).unwrap());
                }
                for (name, value) in &reply.headers {
                    response = response.with_header(
                        Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap(),
                    );
                }
                let _ = request.respond(response);
            }
        });
        Self {
            base,
            log,
            routes,
            server,
        }
    }

    /// Déclare (ou remplace) la réponse à `method path`.
    pub fn route(
        &self,
        method: &str,
        path: &str,
        handler: impl Fn(&Req) -> Reply + Send + Sync + 'static,
    ) {
        self.routes
            .lock()
            .unwrap()
            .insert((method.into(), path.into()), Box::new(handler));
    }

    /// Nombre de requêtes reçues jusqu'ici.
    pub fn hits(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    pub fn requests(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.server.unblock();
    }
}
