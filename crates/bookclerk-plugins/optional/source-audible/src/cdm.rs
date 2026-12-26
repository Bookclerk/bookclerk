//! The Widevine device (CDM) a fetch signs its license challenges with.
//!
//! Audible's Widevine path needs an L3 device file (`.wvd`). A fetch takes,
//! in this order:
//!
//! 1. the operator's own file (the `widevine_device` secret setting);
//! 2. the one kept in the account's sealed credentials (`widevine_b64`);
//! 3. a new one from classic Libation's AudibleCdm service, unless
//!    `output.widevine_cdm_provider` is `off`.
//!
//! A provisioned device goes back to the host inside the account's
//! credentials ([`AccountCdm::provisioned`]), which seals it, so an account
//! is provisioned once. This process also remembers it: fetches running
//! together share one request, and a fetch that fails after provisioning
//! does not ask again while the guest runs.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use audible_rs::auth::Authenticator;
use audible_rs::widevine::{provider, Cdm, Device};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::error::{AudibleError, Result};
use crate::guest::authenticator_from_credentials;

/// Amazon Android device type id required for Widevine drmlicense grants.
const ANDROID_DEVICE_TYPE: &str = "A10KISP2GWF0E4";

/// Classic Libation's AudibleCdm endpoint, which answers a signed account
/// request with an L3 `.wvd` for that account.
pub const DEFAULT_WIDEVINE_CDM_PROVIDER: &str =
    "https://ollj0gz40d.execute-api.us-west-2.amazonaws.com/default/AudibleCdm";

/// Largest device file accepted, in bytes. Real ones are a few KiB, and the
/// file must fit in the account's credentials (64 KiB) in base64 beside the
/// sign-in.
pub const MAX_WVD_BYTES: usize = provider::MAX_WVD_BYTES;

/// The credentials field that holds the account's device file in base64.
pub(crate) const WIDEVINE_FIELD: &str = "widevine_b64";

/// The secret setting that holds the operator's own device file in base64.
pub const OWN_DEVICE_SETTING: &str = "widevine_device";

/// The operator's own device file as the `widevine_device` setting holds it:
/// base64 text, not checked until a fetch needs it, so a bad value fails that
/// fetch and nothing else. It holds a private key, so its `Debug` shows only
/// the length.
#[derive(Clone, PartialEq, Eq)]
pub struct OwnDevice(String);

impl OwnDevice {
    /// Reads the setting from the instance's `SECRETS` object.
    ///
    /// # Arguments
    ///
    /// * `secrets` - The `SECRETS` binding as JSON; `Null` when the plugin
    ///   was given none.
    ///
    /// # Returns
    ///
    /// `None` when the setting is unset. Blank text is a device that does
    /// not load, so a mistake never falls back to the service.
    #[must_use]
    pub fn from_secrets(secrets: &Value) -> Option<Self> {
        let text = secrets.get(OWN_DEVICE_SETTING)?.as_str()?;
        Some(Self(text.to_owned()))
    }

    /// Checks that a fetch could use the setting: that its base64 decodes to
    /// a device file [`check_wvd`] accepts. Public so the `widevine_device`
    /// fuzz target and its replay test drive the decoding a fetch runs.
    ///
    /// # Errors
    ///
    /// Returns [`AudibleError::Widevine`] naming the setting, never quoting
    /// the value, when it does not.
    pub fn check(&self) -> Result<()> {
        self.load().map(|_| ())
    }

    /// Loads the device. White space in the base64 is ignored: tools wrap
    /// long lines.
    ///
    /// # Errors
    ///
    /// Returns [`AudibleError::Widevine`] naming the setting, never quoting
    /// the value, when it is not base64 or not a usable device file.
    fn load(&self) -> Result<WidevineCdm> {
        let encoded: String = self.0.split_ascii_whitespace().collect();
        STANDARD
            .decode(encoded)
            .map_err(|_| AudibleError::Widevine("the value is not base64".into()))
            .and_then(|bytes| load_wvd(&bytes))
            .map_err(|err| {
                AudibleError::Widevine(format!(
                    "the Audible plugin's `{OWN_DEVICE_SETTING}` setting: {err}"
                ))
            })
    }
}

impl std::fmt::Debug for OwnDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OwnDevice({} bytes)", self.0.len())
    }
}

/// Loaded Widevine CDM client.
pub struct WidevineCdm {
    /// Initialized Widevine L3 device used to mint license challenges.
    pub(crate) cdm: Cdm,
}

/// The bytes of a `.wvd` device file that [`check_wvd`] accepts. It holds a
/// private key, so its `Debug` shows only the length.
#[derive(Clone)]
pub(crate) struct Wvd(Arc<[u8]>);

impl Wvd {
    /// The file in base64, as the credentials carry it.
    pub(crate) fn to_base64(&self) -> String {
        STANDARD.encode(&self.0)
    }
}

impl std::fmt::Debug for Wvd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Wvd({} bytes)", self.0.len())
    }
}

/// Where the CDM of a fetch came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CdmOrigin {
    /// The operator's own file.
    Configured,
    /// The account's sealed credentials.
    Account,
    /// The provisioning service, in this process.
    Provisioned,
}

/// One account's CDM during a fetch: what its credentials hold, and what the
/// fetch provisioned.
pub(crate) struct AccountCdm<'a> {
    /// The account's credentials as the host sent them.
    credentials: &'a Value,
    /// The device this fetch got because the credentials had none.
    provisioned: Mutex<Option<Wvd>>,
}

impl<'a> AccountCdm<'a> {
    /// The CDM state of the account `credentials` belong to.
    pub(crate) fn new(credentials: &'a Value) -> Self {
        Self {
            credentials,
            provisioned: Mutex::new(None),
        }
    }

    /// The device file the credentials lack and the fetch got, for the host
    /// to seal with them; `None` when the fetch provisioned nothing.
    pub(crate) fn provisioned(&self) -> Option<Wvd> {
        self.provisioned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Loads the device kept in the credentials.
    ///
    /// # Returns
    ///
    /// `None` when they hold none, or one that does not load (logged).
    fn stored(&self) -> Option<WidevineCdm> {
        let encoded = self.credentials.get(WIDEVINE_FIELD)?.as_str()?;
        let loaded = STANDARD
            .decode(encoded)
            .map_err(|_| AudibleError::Widevine("the device file is not base64".into()))
            .and_then(|bytes| load_wvd(&bytes));
        match loaded {
            Ok(cdm) => Some(cdm),
            Err(err) => {
                tracing::warn!(error = %err, "the Widevine CDM kept with the account does not load");
                None
            }
        }
    }
}

/// Which provisioning a remembered device answers: the service asked and the
/// Audible device registration it was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProvisionKey {
    /// The provisioning service's URL.
    endpoint: String,
    /// Serial number of the account's Audible device registration, new at
    /// each sign-in.
    device_serial: String,
}

/// Devices provisioned by this process. Each cell is filled once, by the
/// first fetch that needs it; a failure leaves it empty for the next one.
static PROVISIONED: LazyLock<Mutex<HashMap<ProvisionKey, Arc<OnceCell<Wvd>>>>> =
    LazyLock::new(Mutex::default);

/// The endpoint to ask for a device file.
///
/// # Arguments
///
/// * `allowed` - `FetchOptions.widevineCdmProvider`: `default` or a URL once
///   the account's owner allowed that service; `None` before.
///
/// # Errors
///
/// Returns [`AudibleError::CdmServiceNotAllowed`] for `None` and
/// [`AudibleError::Widevine`] when the operator turned the service off.
pub fn cdm_endpoint(allowed: Option<&str>) -> Result<&str> {
    match allowed.map(str::trim) {
        None | Some("") => Err(AudibleError::CdmServiceNotAllowed),
        Some("off") => Err(AudibleError::Widevine(
            "this account has no Widevine CDM (.wvd) and output.widevine_cdm_provider is off; \
             save your own file as the Audible plugin's widevine_device setting, or turn the \
             provider on in Settings → Files and names"
                .into(),
        )),
        Some("default") => Ok(DEFAULT_WIDEVINE_CDM_PROVIDER),
        Some(url) => Ok(url),
    }
}

/// Finds the CDM for a Widevine fetch, provisioning one when the account has
/// none (see the [module docs](self) for the order).
///
/// An operator's own file that does not load is an error: whoever set one
/// chose not to ask the provisioning service.
///
/// # Arguments
///
/// * `own` - The operator's own device file, when the setting holds one.
/// * `account` - The account's credentials; remembers a provisioned device.
/// * `provider_url` - The service the owner allowed ([`cdm_endpoint`]).
///
/// # Returns
///
/// The loaded CDM and where it came from.
///
/// # Errors
///
/// Returns [`AudibleError::Widevine`] when the operator's own file does not
/// load, or when the account has no usable device and provisioning is off or
/// fails, and [`AudibleError::CdmServiceNotAllowed`] when the owner has not
/// allowed it.
pub(crate) async fn ensure_widevine_cdm(
    own: Option<&OwnDevice>,
    account: &AccountCdm<'_>,
    provider_url: Option<&str>,
) -> Result<(WidevineCdm, CdmOrigin)> {
    if let Some(own) = own {
        return Ok((own.load()?, CdmOrigin::Configured));
    }
    if let Some(cdm) = account.stored() {
        return Ok((cdm, CdmOrigin::Account));
    }
    let endpoint = cdm_endpoint(provider_url)?;
    let wvd = provisioned_wvd(account.credentials, endpoint).await?;
    let cdm = load_wvd(&wvd.0)?;
    *account
        .provisioned
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(wvd);
    Ok((cdm, CdmOrigin::Provisioned))
}

/// The device this process provisioned for the account's registration at
/// `endpoint`, asking the service when it has none yet. Fetches that arrive
/// together wait for the same request.
///
/// # Errors
///
/// Returns an error when the credentials do not decode or provisioning
/// fails.
async fn provisioned_wvd(credentials: &Value, endpoint: &str) -> Result<Wvd> {
    let auth = authenticator_from_credentials(credentials)?;
    let device_serial = auth.device_serial().ok_or_else(reconnect_needed)?;
    let key = ProvisionKey {
        endpoint: endpoint.to_string(),
        device_serial: device_serial.to_string(),
    };
    let cell = Arc::clone(
        PROVISIONED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key)
            .or_default(),
    );
    cell.get_or_try_init(|| provision(&auth, endpoint))
        .await
        .cloned()
}

/// Asks the provisioning service at `endpoint` for a new L3 device.
///
/// The service proves the account by replaying a request this signs: one
/// `GET /1.0/account/information`. It gets that signed request with
/// its device token (`x-adp-token`), never the access or refresh token or
/// the signing key, so it cannot sign another.
///
/// # Errors
///
/// Returns [`AudibleError::Widevine`] when the account is not registered as
/// an Android device, has no signing key, or the service fails or answers
/// something that is not a device file.
async fn provision(auth: &Authenticator, endpoint: &str) -> Result<Wvd> {
    /// The request the service replays.
    const ACCOUNT_PATH: &str = "/1.0/account/information";

    let device_type = auth.device_type().unwrap_or("unknown");
    if device_type != ANDROID_DEVICE_TYPE {
        return Err(AudibleError::Widevine(format!(
            "Widevine L3 needs an Android-registered account (device_type={device_type:?}). \
             Re-connect Audible from the Bookclerk Accounts UI"
        )));
    }
    let signer = auth.signer().cloned().ok_or_else(reconnect_needed)?;
    let api_url = format!("https://api.audible.{}{ACCOUNT_PATH}", auth.locale().domain);
    let signed = tokio::task::spawn_blocking(move || signer.sign_request("GET", ACCOUNT_PATH, b""))
        .await
        .map_err(|err| AudibleError::Widevine(format!("CDM sign task failed: {err}")))?;

    tracing::info!(endpoint, "provisioning a Widevine L3 CDM");
    let bytes = provider::fetch_wvd(endpoint, &api_url, &signed)
        .await
        .map_err(|err| AudibleError::Widevine(err.to_string()))?;
    check_wvd(&bytes)?;
    tracing::info!(bytes = bytes.len(), "Widevine L3 CDM provisioned");
    Ok(Wvd(bytes.into()))
}

/// The error for a sign-in without the device data provisioning needs.
fn reconnect_needed() -> AudibleError {
    AudibleError::Widevine(
        "the account has no signing material; re-connect Audible from the Bookclerk Accounts UI"
            .into(),
    )
}

/// Checks that `bytes` are a `.wvd` device file a fetch could use: at most
/// [`MAX_WVD_BYTES`], a complete version 1 or 2 layout, and a readable RSA
/// private key.
///
/// # Arguments
///
/// * `bytes` - The file, from the provisioning service, the account's
///   credentials or the operator.
///
/// # Errors
///
/// Returns [`AudibleError::Widevine`] saying which rule failed, never
/// quoting the file.
pub fn check_wvd(bytes: &[u8]) -> Result<()> {
    load_wvd(bytes).map(|_| ())
}

/// Loads a device file under the rules of [`check_wvd`].
///
/// # Errors
///
/// As [`check_wvd`].
fn load_wvd(bytes: &[u8]) -> Result<WidevineCdm> {
    if bytes.len() > MAX_WVD_BYTES {
        return Err(AudibleError::Widevine(format!(
            "the device file is over {MAX_WVD_BYTES} bytes"
        )));
    }
    let device = Device::from_wvd(bytes)
        .map_err(|err| AudibleError::Widevine(format!("the device file does not parse: {err}")))?;
    let cdm = Cdm::from_device(&device)
        .map_err(|err| AudibleError::Widevine(format!("the device file does not load: {err}")))?;
    Ok(WidevineCdm { cdm })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// A synthetic L3 device file with a throwaway key (a fuzz seed).
    pub(crate) const DEVICE_FILE: &[u8] =
        include_bytes!("../../../../../fuzz/corpus/widevine_device/v2_android_l3");

    /// [`DEVICE_FILE`] as a provisioned device.
    pub(crate) fn device_file() -> Wvd {
        Wvd(DEVICE_FILE.into())
    }

    /// PEM of the throwaway key inside [`DEVICE_FILE`], for signing requests.
    fn signing_key_pem() -> String {
        let len = usize::from(DEVICE_FILE[7]) * 256 + usize::from(DEVICE_FILE[8]);
        let body = STANDARD.encode(&DEVICE_FILE[9..9 + len]);
        let label = "RSA PRIVATE KEY";
        let mut pem = format!("-----BEGIN {label}-----\n");
        for line in body.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).unwrap());
            pem.push('\n');
        }
        pem.push_str(&format!("-----END {label}-----\n"));
        pem
    }

    /// Credentials of an account registered as an Android device `serial`.
    pub(crate) fn credentials(serial: &str) -> Value {
        credentials_of(serial, ANDROID_DEVICE_TYPE)
    }

    /// Credentials of an account registered as a `device_type` `serial`.
    fn credentials_of(serial: &str, device_type: &str) -> Value {
        let auth = Authenticator::from_value(json!({
            "country_code": "us",
            "identity": {"customer_id": "amzn1.account.TEST"},
            "device": {"device_type": device_type, "serial": serial},
            "signing": {
                "adp_token": "{enc:synthetic-adp}",
                "device_private_key": signing_key_pem(),
            },
            "bearer": {
                "access_token": "Atna|synthetic",
                "refresh_token": "Atnr|synthetic",
                "expires": 9_999_999_999.0
            }
        }))
        .unwrap();
        crate::guest::credentials_json_from_auth(&auth, None).unwrap()
    }

    /// A provisioning service that answers `response` exactly `times` times.
    pub(crate) async fn provider_answering(response: ResponseTemplate, times: u64) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(response)
            .expect(times)
            .mount(&server)
            .await;
        server
    }

    /// The error text of a refused [`ensure_widevine_cdm`].
    async fn refusal(own: Option<&OwnDevice>, creds: &Value, provider: &str) -> String {
        let account = AccountCdm::new(creds);
        let err = ensure_widevine_cdm(own, &account, Some(provider))
            .await
            .err()
            .expect("no CDM");
        assert!(account.provisioned().is_none());
        assert!(matches!(err, AudibleError::Widevine(_)), "{err}");
        err.to_string()
    }

    #[tokio::test]
    async fn an_account_is_provisioned_once_and_sends_only_a_signed_request() {
        let server =
            provider_answering(ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE), 1).await;
        let creds = credentials("SERIAL-ONCE");
        let uri = server.uri();
        let (one, two) = (AccountCdm::new(&creds), AccountCdm::new(&creds));
        let (a, b) = tokio::join!(
            ensure_widevine_cdm(None, &one, Some(&uri)),
            ensure_widevine_cdm(None, &two, Some(&uri)),
        );
        assert_eq!(a.unwrap().1, CdmOrigin::Provisioned);
        assert_eq!(b.unwrap().1, CdmOrigin::Provisioned);
        // Both hand it back: whichever the host keeps, the account has it.
        for account in [&one, &two] {
            let wvd = account.provisioned().unwrap();
            assert_eq!(wvd.to_base64(), STANDARD.encode(DEVICE_FILE));
            assert_eq!(
                format!("{wvd:?}"),
                format!("Wvd({} bytes)", DEVICE_FILE.len())
            );
        }

        let sent: Vec<Request> = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&sent[0].body).unwrap();
        assert_eq!(
            body["Url"],
            "https://api.audible.com/1.0/account/information"
        );
        let headers = body["Headers"].as_object().unwrap();
        assert_eq!(headers.len(), 3);
        assert_eq!(headers["x-adp-token"], "{enc:synthetic-adp}");
        let text = String::from_utf8_lossy(&sent[0].body);
        assert!(!text.contains("Atna|") && !text.contains("Atnr|") && !text.contains("PRIVATE"));
    }

    #[tokio::test]
    async fn a_kept_device_is_used_without_asking_the_provider() {
        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let mut creds = credentials("SERIAL-KEPT");
        creds[WIDEVINE_FIELD] = json!(STANDARD.encode(DEVICE_FILE));
        // Also with provisioning off: `off` stops asking, not using.
        for provider in [server.uri().as_str(), "off"] {
            let account = AccountCdm::new(&creds);
            let (_, origin) = ensure_widevine_cdm(None, &account, Some(provider))
                .await
                .unwrap();
            assert_eq!(origin, CdmOrigin::Account);
            assert!(account.provisioned().is_none());
        }
    }

    #[tokio::test]
    async fn a_kept_device_that_does_not_load_is_replaced() {
        for (serial, kept) in [("SERIAL-B64", "%%%"), ("SERIAL-GARBAGE", "Z2FyYmFnZQ==")] {
            let server =
                provider_answering(ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE), 1).await;
            let mut creds = credentials(serial);
            creds[WIDEVINE_FIELD] = json!(kept);
            let account = AccountCdm::new(&creds);
            let (_, origin) = ensure_widevine_cdm(None, &account, Some(&server.uri()))
                .await
                .unwrap();
            assert_eq!(origin, CdmOrigin::Provisioned);
            assert!(account.provisioned().is_some());
        }
    }

    #[tokio::test]
    async fn the_operators_own_file_wins_and_never_falls_back() {
        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let creds = credentials("SERIAL-OWN");
        let own = |text: &str| OwnDevice::from_secrets(&json!({ OWN_DEVICE_SETTING: text }));

        let blank = refusal(own(" \n").as_ref(), &creds, &server.uri()).await;
        assert!(blank.contains(OWN_DEVICE_SETTING), "{blank}");
        for broken in ["own.wvd", &STANDARD.encode(b"WVD")] {
            let err = refusal(own(broken).as_ref(), &creds, &server.uri()).await;
            assert!(err.contains(OWN_DEVICE_SETTING), "{err}");
            assert!(!err.contains(broken), "{err}");
        }

        // As a tool that wraps its lines writes it.
        let encoded = STANDARD.encode(DEVICE_FILE);
        let (first, rest) = encoded.split_at(76);
        for text in [encoded.clone(), format!("{first}\r\n{rest}\n")] {
            let own = own(&text);
            let account = AccountCdm::new(&creds);
            // Neither the service nor the owner is asked, whatever is allowed.
            for provider in [Some(server.uri()), None] {
                let (_, origin) = ensure_widevine_cdm(own.as_ref(), &account, provider.as_deref())
                    .await
                    .unwrap();
                assert_eq!(origin, CdmOrigin::Configured);
            }
            assert!(account.provisioned().is_none());
            assert_eq!(
                format!("{:?}", own.unwrap()),
                format!("OwnDevice({} bytes)", text.len())
            );
        }
    }

    #[test]
    fn an_unset_setting_is_no_device() {
        for secrets in [Value::Null, json!({}), json!({ OWN_DEVICE_SETTING: 7 })] {
            assert_eq!(OwnDevice::from_secrets(&secrets), None);
        }
    }

    #[tokio::test]
    async fn provisioning_is_refused_when_off_or_the_sign_in_cannot_prove_itself() {
        let off = refusal(None, &credentials("SERIAL-OFF"), "off").await;
        assert!(off.contains("output.widevine_cdm_provider is off"), "{off}");

        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let ios = credentials_of("SERIAL-IOS", "A2CZJZGLK2JJVM");
        let err = refusal(None, &ios, &server.uri()).await;
        assert!(err.contains("Android-registered"), "{err}");

        let bare = Authenticator::from_value(json!({"country_code": "us"})).unwrap();
        let bare = crate::guest::credentials_json_from_auth(&bare, None).unwrap();
        let err = refusal(None, &bare, &server.uri()).await;
        assert!(err.contains("re-connect Audible"), "{err}");
    }

    #[tokio::test]
    async fn a_failed_answer_is_refused_unquoted_and_asked_again_next_time() {
        let creds = credentials("SERIAL-FAIL");
        let server = MockServer::start().await;
        let echo = "{enc:synthetic-adp}";
        for response in [
            ResponseTemplate::new(502).set_body_string(echo),
            ResponseTemplate::new(200).set_body_string(echo),
            ResponseTemplate::new(200).set_body_bytes(vec![b'W'; MAX_WVD_BYTES + 1]),
        ] {
            Mock::given(method("POST"))
                .respond_with(response)
                .up_to_n_times(1)
                .expect(1)
                .mount(&server)
                .await;
            let err = refusal(None, &creds, &server.uri()).await;
            assert!(!err.contains("synthetic-adp"), "{err}");
        }
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE))
            .expect(1)
            .mount(&server)
            .await;
        let account = AccountCdm::new(&creds);
        ensure_widevine_cdm(None, &account, Some(&server.uri()))
            .await
            .unwrap();
        assert!(account.provisioned().is_some());
    }

    #[test]
    fn a_device_file_over_the_cap_is_refused() {
        let mut long = DEVICE_FILE.to_vec();
        long.resize(MAX_WVD_BYTES, 0);
        assert!(check_wvd(&long).is_ok());
        long.push(0);
        assert!(check_wvd(&long).is_err());
    }

    /// Without the owner's permission nothing is sent, whatever else is
    /// set up.
    #[tokio::test]
    async fn an_account_whose_owner_allowed_nothing_sends_nothing() {
        let creds = credentials("SERIAL-ASK");
        for unsaid in [None, Some(""), Some(" ")] {
            let account = AccountCdm::new(&creds);
            let refused = ensure_widevine_cdm(None, &account, unsaid).await;
            assert!(matches!(refused, Err(AudibleError::CdmServiceNotAllowed)));
            assert!(account.provisioned().is_none());
        }
    }

    #[test]
    fn the_allowed_service_names_the_endpoint() {
        assert_eq!(
            cdm_endpoint(Some("default")).unwrap(),
            DEFAULT_WIDEVINE_CDM_PROVIDER
        );
        assert_eq!(
            cdm_endpoint(Some("https://example.test/cdm")).unwrap(),
            "https://example.test/cdm"
        );
        assert!(matches!(
            cdm_endpoint(Some("off")),
            Err(AudibleError::Widevine(_))
        ));
    }
}
