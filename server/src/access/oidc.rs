//! Confidential authorization-code flow. Each ticket lives in this process only.
//! A restart invalidates pending browser handoffs; durable links stay in SQLite.
use super::*;
use axum::{extract::Query, response::Redirect};
use openidconnect::{
    AccessTokenHash, AdditionalClaims, AuthorizationCode, Client, ClientId, ClientSecret,
    CsrfToken, EmptyExtraTokenFields, EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest,
    HttpResponse, IdTokenFields, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, StandardErrorResponse, StandardTokenResponse,
    TokenResponse, core::*,
};
use reqwest::{Method, Url};
use std::time::Duration;

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Groups {
    #[serde(default)]
    groups: Vec<String>,
}
impl AdditionalClaims for Groups {}
type Tokens = StandardTokenResponse<
    IdTokenFields<
        Groups,
        EmptyExtraTokenFields,
        CoreGenderClaim,
        CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm,
    >,
    CoreTokenType,
>;
type ClientWithGroups = Client<
    Groups,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    Tokens,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

const CALLBACK: &str = "/api/oidc/callback";
const BROWSER: &str = "requiem_oidc_browser=";

pub(super) struct Provider {
    issuer: IssuerUrl,
    client: ClientId,
    secret: ClientSecret,
    callback: RedirectUrl,
    tickets: Mutex<HashMap<[u8; 32], Ticket>>,
}

struct Ticket {
    binding: String,
    expires: Instant,
    payload: Payload,
}
enum Payload {
    Login {
        nonce: Nonce,
        verifier: PkceCodeVerifier,
        mobile: Option<Mobile>,
    },
    Grant {
        subject: String,
    },
}
fn secure(raw: &str) -> io::Result<Url> {
    Url::parse(raw)
        .ok()
        .filter(|url| {
            url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && (url.scheme() == "https"
                    || (url.scheme() == "http"
                        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        })
        .ok_or_else(|| io::Error::other("invalid OIDC origin"))
}
impl Provider {
    pub(super) fn open(config: &Config) -> io::Result<Option<Self>> {
        let cfg = &config.access;
        let Some(issuer) = &cfg.oidc_issuer else {
            return Ok(None);
        };
        secure(issuer)?;
        let bad = || io::Error::other("invalid OIDC configuration");
        let origin = config.public_origin.as_ref().ok_or_else(bad)?;
        let secret = fs::read_to_string(cfg.client_secret_file.as_ref().ok_or_else(bad)?)?;
        if secure(origin)?.path() != "/"
            || cfg.client_id.is_empty()
            || secret.trim().is_empty()
            || cfg.android_package.is_empty()
            || !cfg
                .android_package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b))
        {
            return Err(bad());
        }
        Ok(Some(Self {
            issuer: IssuerUrl::new(issuer.clone()).map_err(|_| bad())?,
            client: ClientId::new(cfg.client_id.clone()),
            secret: ClientSecret::new(secret.trim().to_owned()),
            callback: RedirectUrl::new(format!("{}{CALLBACK}", origin.trim_end_matches('/')))
                .map_err(|_| bad())?,
            tickets: Mutex::default(),
        }))
    }
    async fn put(&self, binding: String, payload: Payload, ttl: u64) -> Result<String> {
        let mut tickets = self.tickets.lock().await;
        let now = Instant::now();
        tickets.retain(|_, t| t.expires > now);
        if tickets.len() >= 2048 {
            return Err(limited());
        }
        let code = random()?;
        tickets.insert(
            Sha256::digest(&code).into(),
            Ticket {
                binding,
                expires: now + Duration::from_secs(ttl),
                payload,
            },
        );
        Ok(code)
    }
    async fn take(&self, code: &str, binding: &str, grant: bool) -> Result<Payload> {
        let mut tickets = self.tickets.lock().await;
        let key: [u8; 32] = Sha256::digest(code).into();
        let ticket = tickets.get(&key).ok_or_else(invalid)?;
        if ticket.binding != binding
            || ticket.expires <= Instant::now()
            || matches!(ticket.payload, Payload::Grant { .. }) != grant
        {
            return Err(invalid());
        }
        Ok(tickets.remove(&key).ok_or_else(invalid)?.payload)
    }
    fn check_endpoint(&self, endpoint: &str) -> io::Result<()> {
        if secure(endpoint)?.origin() != self.issuer.url().origin() {
            return Err(io::Error::other("unexpected identity origin"));
        }
        Ok(())
    }
    fn send(
        &self,
        s: &Server,
        request: HttpRequest,
    ) -> impl Future<Output = io::Result<HttpResponse>> + Send + 'static + use<> {
        let checked = self.check_endpoint(&request.uri().to_string());
        let clients = s.clients.clone();
        async move {
            checked?;
            clients.identity_request(request).await
        }
    }
    async fn client(&self, s: &Server) -> Result<ClientWithGroups> {
        let metadata =
            CoreProviderMetadata::discover_async(self.issuer.clone(), &|req| self.send(s, req))
                .await
                .map_err(|_| upstream())?;
        self.check_endpoint(metadata.authorization_endpoint().as_str())
            .map_err(|_| upstream())?;
        self.check_endpoint(metadata.token_endpoint().ok_or_else(upstream)?.as_str())
            .map_err(|_| upstream())?;
        Ok(ClientWithGroups::from_provider_metadata(
            metadata,
            self.client.clone(),
            Some(self.secret.clone()),
        )
        .set_redirect_uri(self.callback.clone()))
    }
    async fn verify(
        &self,
        s: &Server,
        code: String,
        nonce: Nonce,
        verifier: PkceCodeVerifier,
    ) -> Result<String> {
        let client = self.client(s).await?;
        let tokens = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| upstream())?
            .set_pkce_verifier(verifier)
            .request_async(&|req| self.send(s, req))
            .await
            .map_err(|_| ApiError::expired())?;
        let id = tokens.id_token().ok_or_else(ApiError::expired)?;
        let check = client
            .id_token_verifier()
            .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256]);
        let claims = id.claims(&check, &nonce).map_err(|_| ApiError::expired())?;
        if let Some(expected) = claims.access_token_hash() {
            let actual = AccessTokenHash::from_token(
                tokens.access_token(),
                id.signing_alg().map_err(|_| forbidden())?,
                id.signing_key(&check).map_err(|_| forbidden())?,
            )
            .map_err(|_| forbidden())?;
            if *expected != actual {
                return Err(forbidden());
            }
        }
        let group = &s.config.access.group;
        let sub = claims.subject().as_str();
        if !(1..=255).contains(&sub.len())
            || claims.issue_time().timestamp_millis() > now_ms() + 30_000
            || claims
                .authorized_party()
                .is_some_and(|id| id != &self.client)
            || (!group.is_empty() && !claims.additional_claims().groups.contains(group))
        {
            return Err(forbidden());
        }
        Ok(sub.to_owned())
    }
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/oidc/config", get(configuration))
        .route("/api/oidc/web", post(start_web))
        .route("/api/oidc/mobile", get(start_mobile))
        .route(CALLBACK, get(callback))
        .route("/api/oidc/exchange", post(exchange))
}
fn provider(s: &Server) -> Result<&Provider> {
    s.access.oidc.as_ref().ok_or_else(missing)
}
async fn configuration(State(s): State<App>) -> Json<Value> {
    Json(json!({"enabled":s.access.oidc.is_some()}))
}
#[derive(Deserialize)]
struct Mobile {
    client: String,
    challenge: String,
}
fn base64url(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
async fn start_mobile(State(s): State<App>, Query(m): Query<Mobile>) -> Result<Response> {
    if !matches!(m.client.as_str(), "android" | "android-debug")
        || m.challenge.len() != 43
        || !base64url(&m.challenge)
    {
        return Err(invalid());
    }
    begin(&s, Some(m)).await
}
async fn start_web(State(s): State<App>, headers: HeaderMap) -> Result<Response> {
    session::check_web(&headers, s.config.public_origin.as_deref())?;
    begin(&s, None).await
}
fn browser_cookie(s: &Server, value: &str) -> Result<HeaderValue> {
    let age = if value.is_empty() { 0 } else { 600 };
    let secure = if s.config.access.secure_cookie {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{BROWSER}{value}; Path={CALLBACK}; Max-Age={age}; HttpOnly; SameSite=Lax{secure}"
    ))
    .map_err(|_| invalid())
}
fn digest(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(value.as_bytes()))
}
async fn begin(s: &Server, mobile: Option<Mobile>) -> Result<Response> {
    let provider = provider(s)?;
    let client = provider.client(s).await?;
    let browser = random()?;
    let nonce = Nonce::new_random();
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let app = mobile.is_some();
    let state = provider
        .put(
            digest(&browser),
            Payload::Login {
                nonce: nonce.clone(),
                verifier,
                mobile,
            },
            600,
        )
        .await?;
    let (url, _, _) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            || CsrfToken::new(state),
            || nonce,
        )
        .add_scope(Scope::new("profile".into()))
        .set_pkce_challenge(challenge)
        .url();
    let mut response = if app {
        Redirect::to(url.as_str()).into_response()
    } else {
        Json(json!({"url":url.as_str()})).into_response()
    };
    response
        .headers_mut()
        .insert(header::SET_COOKIE, browser_cookie(s, &browser)?);
    Ok(response)
}
#[derive(Deserialize)]
struct Callback {
    state: String,
    #[serde(default)]
    code: String,
}
/// Where the browser goes when a sign-in does not end well, for the page or the app to say it in
/// words: `denied` when the identity may not enter or has no music account, else `failed`.
fn refused(s: &Server, mobile: Option<&Mobile>, error: &ApiError) -> Response {
    let why = if error.status() == StatusCode::FORBIDDEN {
        "denied"
    } else {
        "failed"
    };
    Redirect::to(&match mobile {
        Some(mobile) => format!("{}?error={why}", app_address(s, mobile)),
        None => format!("/?oidc={why}"),
    })
    .into_response()
}
fn app_address(s: &Server, mobile: &Mobile) -> String {
    let suffix = if mobile.client == "android-debug" {
        ".debug"
    } else {
        ""
    };
    format!(
        "{}{suffix}://oidc/callback",
        s.config.access.android_package
    )
}
async fn callback(
    State(s): State<App>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Result<Response> {
    let p = provider(&s)?;
    let binding = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|v| v.trim().strip_prefix(BROWSER))
        .unwrap_or("");
    let ticket = p.take(&query.state, &digest(binding), false).await;
    let Ok(Payload::Login {
        nonce,
        verifier,
        mobile,
    }) = ticket
    else {
        // Too late, used already or begun in another browser. The cookie stays: it may belong to a
        // sign-in in progress.
        return Ok(refused(&s, None, &invalid()));
    };
    let mut response = accept(&s, p, query.code, nonce, verifier, mobile.as_ref())
        .await
        .unwrap_or_else(|error| refused(&s, mobile.as_ref(), &error));
    response
        .headers_mut()
        .append(header::SET_COOKIE, browser_cookie(&s, "")?);
    Ok(response)
}
async fn accept(
    s: &Server,
    p: &Provider,
    code: String,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
    mobile: Option<&Mobile>,
) -> Result<Response> {
    if code.is_empty() || code.len() > 8192 {
        return Err(forbidden());
    }
    let subject = p.verify(s, code, nonce, verifier).await?;
    if let Some(mobile) = mobile {
        let code = p
            .put(mobile.challenge.clone(), Payload::Grant { subject }, 90)
            .await?;
        let address = format!("{}?code={code}", app_address(s, mobile));
        return Ok(Redirect::to(&address).into_response());
    }
    let issued = session_for(s, p, subject).await?;
    let mut response = Redirect::to("/?oidc=done").into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie(s, &issued.token)?);
    Ok(response)
}
#[derive(Deserialize)]
struct Exchange {
    code: String,
    verifier: String,
}
async fn exchange(State(s): State<App>, Json(body): Json<Exchange>) -> Result<Response> {
    if !(43..=128).contains(&body.verifier.len()) || !base64url(&body.verifier) {
        return Err(invalid());
    }
    let p = provider(&s)?;
    let Payload::Grant { subject } = p.take(&body.code, &digest(&body.verifier), true).await?
    else {
        return Err(invalid());
    };
    session_for(&s, p, subject).await?.response(&s, false)
}
async fn session_for(s: &Server, p: &Provider, subject: String) -> Result<Issued> {
    let _guard = s.access.changes.read().await;
    let issuer = p.issuer.as_str().to_owned();
    let (uid, bytes) = s
        .store
        .facts
        .read(move |c| {
            let link = c
                .query_row(
                    "SELECT a.navidrome_user_id,o.credential FROM accounts a
             JOIN oidc_links o ON a.id=o.account_id
             WHERE o.issuer=? AND o.subject=? AND a.state='active' AND o.credential_version=1",
                    (issuer, subject),
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?;
            Ok(link)
        })?
        .await?
        .ok_or_else(forbidden)?;
    let grant = Credential::open(s, &bytes)?;
    navidrome::check_id(&uid)?;
    let user: navidrome::User = navidrome::call(
        s,
        Method::GET,
        &format!("api/user/{uid}"),
        navidrome::Auth::Proxy(&grant.username),
        None,
    )
    .await?;
    if user.id != uid || user.name != grant.username {
        return Err(forbidden());
    }
    navidrome::ping(s, &grant).await?;
    issue(s, user, grant).await
}

pub(super) async fn bind(s: &Server, login: Login, uid: String, subject: String) -> Result<()> {
    let issuer = provider(s)?.issuer.as_str().to_owned();
    if !(1..=255).contains(&subject.len()) {
        return Err(invalid());
    }
    let (user, grant) = navidrome::authenticate(s, &login).await?;
    if uid != user.id {
        return Err(conflict());
    }
    let sealed = grant.seal(s)?;
    let linked = s
        .store
        .facts
        .write(move |c| {
            let count = c.execute(
                "INSERT INTO oidc_links(issuer,subject,account_id,credential,credential_version)
             SELECT ?1,?2,id,?3,1 FROM accounts
             WHERE navidrome_user_id=?4 AND username=?5 AND state='active'
             ON CONFLICT(issuer,subject) DO UPDATE SET
                credential=excluded.credential,credential_version=1
             WHERE oidc_links.account_id=excluded.account_id",
                (issuer, subject, sealed, uid, user.name),
            )?;
            Ok(count == 1)
        })?
        .await?;
    if !linked {
        return Err(conflict());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn expired_wrong_kind_and_replayed_tickets_never_succeed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("client");
        fs::write(&file, "fixture").unwrap();
        let cfg = Config {
            public_origin: Some("https://music.example".into()),
            access: AccessConfig {
                oidc_issuer: Some("https://issuer.example/".into()),
                client_id: "music".into(),
                client_secret_file: Some(file),
                ..Default::default()
            },
            ..Default::default()
        };
        let provider = Provider::open(&cfg).unwrap().unwrap();
        let grant = || Payload::Grant {
            subject: "local".into(),
        };
        let expired = provider.put("binding".into(), grant(), 0).await.unwrap();
        assert!(provider.take(&expired, "binding", true).await.is_err());
        let code = provider.put("binding".into(), grant(), 90).await.unwrap();
        assert!(provider.take(&code, "binding", false).await.is_err());
        assert!(provider.take(&code, "other", true).await.is_err());
        let (one, two) = tokio::join!(
            provider.take(&code, "binding", true),
            provider.take(&code, "binding", true)
        );
        assert_ne!(one.is_ok(), two.is_ok());
        assert!(provider.tickets.lock().await.is_empty());
        assert!(
            provider
                .check_endpoint("https://other.example/token")
                .is_err()
        );
    }

    /// #2: whoever may not enter reads why, on the page or in the app, and never a bare JSON.
    #[tokio::test]
    async fn a_refused_sign_in_goes_back_to_the_page_or_the_app() {
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("client");
        fs::write(&file, "fixture").unwrap();
        let s = Server::open(Config {
            data: dir.path().join("data"),
            public_origin: Some("https://music.example".into()),
            access: AccessConfig {
                oidc_issuer: Some("https://issuer.example/".into()),
                client_id: "music".into(),
                client_secret_file: Some(file),
                android_package: "org.example.music".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
        // The person said no at the provider, which comes back without a code.
        let back = async |state: &str, browser: &str| {
            let request = axum::http::Request::get(format!("{CALLBACK}?state={state}&error=no"))
                .header(header::COOKIE, format!("{BROWSER}{browser}"))
                .body(axum::body::Body::empty())
                .unwrap();
            let r = s.router().oneshot(request).await.unwrap();
            assert_eq!(r.status(), StatusCode::SEE_OTHER);
            let cookies = r.headers().get_all(header::SET_COOKIE).iter().count();
            let place = r.headers()[header::LOCATION].to_str().unwrap().to_owned();
            (place, cookies)
        };
        for (client, place) in [
            (None, "/?oidc=denied"),
            (
                Some("android"),
                "org.example.music://oidc/callback?error=denied",
            ),
            (
                Some("android-debug"),
                "org.example.music.debug://oidc/callback?error=denied",
            ),
        ] {
            let login = Payload::Login {
                nonce: Nonce::new_random(),
                verifier: PkceCodeChallenge::new_random_sha256().1,
                mobile: client.map(|c| Mobile {
                    client: c.into(),
                    challenge: "c".repeat(43),
                }),
            };
            let provider = s.access.oidc.as_ref().unwrap();
            let state = provider.put(digest("mine"), login, 600).await.unwrap();
            // Another browser learns nothing, and does not end the sign-in in progress.
            assert_eq!(back(&state, "other").await, ("/?oidc=failed".into(), 0));
            assert_eq!(back(&state, "mine").await, (place.into(), 1));
            assert_eq!(back(&state, "mine").await, ("/?oidc=failed".into(), 0));
        }
    }
}
