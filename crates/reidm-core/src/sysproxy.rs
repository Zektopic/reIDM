//! The proxy the computer is set to: a server, or a script (PAC) that names one for each address.
//!
//! The HTTP library reads the environment only (and on macOS the servers in the system's settings). On
//! Windows the settings are asked of WinHTTP here, and a script on macOS is run by CFNetwork: both have
//! the system run it, and reIDM has no JavaScript in it for that. Only a script the settings name is followed. Looking for one on the
//! network (*Automatically detect settings*, on by default) would hold up every first connection
//! where there is none, and let anybody on a café's network choose the proxy.

/// What the settings say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
struct Set {
    script: Option<String>,
    /// `server:port` for everything, or `http=…;https=…;socks=…`.
    server: String,
    /// Where not to use it, separated by `;`: names with `*`, and `<local>` for those without a dot.
    except: String,
}

#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
impl Set {
    /// The proxy without a script, for an address.
    fn fixed(&self, u: &url::Url) -> Option<String> {
        let host = u.host_str()?.trim_matches(['[', ']']).to_ascii_lowercase();
        if self.excepts(&host) {
            return None;
        }
        let of = |scheme: &str| self.server.split([';', ' ']).filter_map(|p| p.trim().split_once('=')).find(|(s, _)| s.eq_ignore_ascii_case(scheme)).map(|(_, p)| p);
        if !self.server.contains('=') {
            return address(&self.server, "http");
        }
        of(u.scheme()).and_then(|p| address(p, "http")).or_else(|| of("socks").and_then(|p| address(p, "socks5h")))
    }

    fn excepts(&self, host: &str) -> bool {
        // This computer is never reached through another one.
        let local = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
        local
            || self.except.split([';', ' ']).map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).any(|e| match e.as_str() {
                "<local>" => !host.contains(['.', ':']),
                e => {
                    let e = e.split_once("://").map_or(e, |(_, e)| e);
                    crate::hf::glob(e, host) || e.starts_with('.') && host.ends_with(e)
                }
            })
    }
}

/// `server:port` as an address the HTTP library takes; it may say its kind itself.
fn address(server: &str, kind: &str) -> Option<String> {
    let s = server.trim().trim_end_matches('/');
    let full = if s.contains("://") { s.to_string() } else { format!("{kind}://{s}") };
    (!s.is_empty() && url::Url::parse(&full).is_ok_and(|u| u.host_str().is_some())).then_some(full)
}

/// Follow the system where the HTTP library doesn't by itself.
pub(crate) fn follow(b: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    #[cfg(windows)]
    {
        // The settings before the environment, where other systems have it the other way round: the browser
        // follows those, and a variable that some program left behind is the last place anybody looks.
        if let Some(set) = win::settings() {
            if let Some(s) = &set.script {
                tracing::info!("the computer's proxy script is followed: {s}");
            }
            let script = set.script.clone().and_then(win::Script::new);
            return b.proxy(reqwest::Proxy::custom(move |u| match (&script, set.excepts(u.host_str().unwrap_or_default())) {
                (Some(s), false) => s.proxy_for(u).unwrap_or_else(|| set.fixed(u)),
                _ => set.fixed(u),
            }));
        }
    }
    // Only for a script: servers the HTTP library finds itself. It takes the environment first, as here.
    #[cfg(target_os = "macos")]
    if let Some(set) = mac::settings().filter(|s| s.script.is_some() && !in_environment()) {
        tracing::info!("the computer's proxy script is followed: {}", set.script.as_deref().unwrap_or_default());
        let script = mac::Script::new(set.script.clone().unwrap_or_default());
        return b.proxy(reqwest::Proxy::custom(move |u| match set.excepts(u.host_str().unwrap_or_default()) {
            true => None,
            false => script.proxy_for(u).unwrap_or_else(|| set.fixed(u)),
        }));
    }
    b
}

/// What the computer's proxy script says of `page`, for a tool that can't run one: a proxy, `""` for none.
/// `None` where there is no script, or it can't be asked. It may have to be fetched: not under a lock.
pub(crate) fn by_script(page: &str) -> Option<String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        let u = url::Url::parse(page.trim()).ok()?;
        #[cfg(windows)]
        let (set, script) = win::settings().and_then(|s| s.script.clone().and_then(win::Script::new).map(|x| (s, x)))?;
        #[cfg(target_os = "macos")]
        let (set, script) = mac::settings().filter(|_| !in_environment()).and_then(|s| s.script.clone().map(mac::Script::new).map(|x| (s, x)))?;
        if set.excepts(u.host_str()?) {
            return Some(String::new());
        }
        script.proxy_for(&u).map(Option::unwrap_or_default)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = page;
        None
    }
}

/// Whether the environment names a proxy.
fn in_environment() -> bool {
    ["http_proxy", "https_proxy", "all_proxy"].iter().any(|n| [n.to_string(), n.to_uppercase()].iter().any(|n| std::env::var(n).is_ok_and(|v| !v.trim().is_empty())))
}

/// Whether a tool, which would look at the environment first, is to see Windows' settings instead: when they
/// name a server. It couldn't follow a script.
pub(crate) fn settings_come_first() -> bool {
    #[cfg(windows)]
    return win::settings().is_some_and(|s| !s.server.is_empty());
    #[cfg(not(windows))]
    false
}

/// Whether nothing on this computer names a proxy that yt-dlp or ffmpeg would find. When in doubt, no.
pub(crate) fn none_is_set() -> bool {
    let named = in_environment();
    #[cfg(windows)]
    return !named && win::settings().is_none_or(|s| s.server.is_empty() && s.script.is_none());
    #[cfg(target_os = "macos")]
    return !named && std::process::Command::new("/usr/sbin/scutil").arg("--proxy").output().is_ok_and(|o| o.status.success() && none_of_macos(&String::from_utf8_lossy(&o.stdout)));
    #[cfg(not(any(windows, target_os = "macos")))]
    return !named;
}

/// `scutil --proxy`, with every kind of proxy off.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn none_of_macos(said: &str) -> bool {
    said.contains("<dictionary>") && !said.lines().filter_map(|l| l.split_once(':')).any(|(k, v)| k.trim().ends_with("Enable") && v.trim() != "0")
}

/// What `scutil --proxy` says of a script, with the servers beside it for when it can't be asked.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn set_of_macos(said: &str) -> Set {
    let get = |key: &str| said.lines().filter_map(|l| l.split_once(" : ")).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty());
    let on = |kind: &str| get(&format!("{kind}Enable")).as_deref() == Some("1");
    let server = |kind: &str| Some(format!("{}:{}", get(&format!("{kind}Proxy")).filter(|_| on(kind))?, get(&format!("{kind}Port"))?));
    let of = [("http", "HTTP"), ("https", "HTTPS"), ("socks", "SOCKS")].iter().filter_map(|(scheme, kind)| Some(format!("{scheme}={}", server(kind)?)));
    // The list of exceptions: lines `0 : *.local` between its braces.
    let list = said.split_once("ExceptionsList : <array> {").and_then(|(_, r)| r.split_once('}')).map_or("", |(l, _)| l);
    let mut except: Vec<String> = list.lines().filter_map(|l| l.split_once(" : ")).map(|(_, v)| v.trim().to_string()).collect();
    if get("ExcludeSimpleHostnames").as_deref() == Some("1") {
        except.push("<local>".into());
    }
    Set { script: get("ProxyAutoConfigURLString").filter(|_| on("ProxyAutoConfig")), server: of.collect::<Vec<_>>().join(";"), except: except.join(";") }
}

/// The proxy that an environment variable names for `url`, and the variable: for saying whose it is when it
/// doesn't answer. Without the user name and password in it.
pub(crate) fn of_environment(url: &str) -> Option<(String, String)> {
    #[cfg(windows)]
    if win::settings().is_some() {
        return None;
    }
    named_in(|v| std::env::var(v).ok(), url)
}

fn named_in(var: impl Fn(&str) -> Option<String>, url: &str) -> Option<(String, String)> {
    let u = url::Url::parse(url).ok()?;
    let get = |name: String| [name.clone(), name.to_ascii_lowercase()].into_iter().find_map(|n| var(&n).filter(|v| !v.trim().is_empty()).map(|v| (n, v)));
    let host = u.host_str()?.trim_matches(['[', ']']);
    let but = get("NO_PROXY".into()).map(|(_, v)| v).unwrap_or_default();
    let direct = crate::Proxy { bypass: but.split(',').map(|h| h.trim().to_string()).filter(|h| !h.is_empty()).collect(), ..Default::default() };
    if but.trim() == "*" || direct.passes_by(host) {
        return None;
    }
    let (name, at) = get(format!("{}_PROXY", u.scheme().to_ascii_uppercase())).or_else(|| get("ALL_PROXY".into()))?;
    let at = url::Url::parse(&address(&at, "http")?).ok()?;
    let port = at.port_or_known_default().map(|p| format!(":{p}")).unwrap_or_default();
    Some((name, format!("{}{port}", at.host_str()?)))
}

/// What a script says of a server: its proxy, or that it has none. Nothing when it can't be asked.
#[cfg(any(windows, target_os = "macos"))]
type Answer = Option<Option<String>>;

/// What a script has said so far, by server.
#[cfg(any(windows, target_os = "macos"))]
#[derive(Default)]
struct Said(std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, Answer)>>);

#[cfg(any(windows, target_os = "macos"))]
impl Said {
    /// The answer for `u`, from memory or by asking `ask`. The script is told the server and nothing
    /// more, as browsers do.
    fn of(&self, u: &url::Url, ask: impl FnOnce(&str) -> Answer) -> Answer {
        use std::time::{Duration, Instant};
        /// How long an answer holds, and how long a script that can't be had or run is left alone.
        const HOLDS: Duration = Duration::from_secs(600);
        const RESTS: Duration = Duration::from_secs(60);
        let site = u.origin().ascii_serialization() + "/";
        if let Some((at, r)) = self.0.lock().unwrap_or_else(|p| p.into_inner()).get(&site) {
            if at.elapsed() < if r.is_some() { HOLDS } else { RESTS } {
                return r.clone();
            }
        }
        // It may have to be fetched first: others go on with this thread's work meanwhile.
        let many = tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        let r = if many { tokio::task::block_in_place(|| ask(&site)) } else { ask(&site) };
        let mut said = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if said.len() > 1000 {
            said.clear();
        }
        said.insert(site, (Instant::now(), r.clone()));
        r
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{address, set_of_macos, Answer, Said, Set};
    use core_foundation::array::{CFArray, CFArrayRef};
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::error::{CFError, CFErrorRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use core_foundation::url::{CFURLRef, CFURL};
    use std::process::Command;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    #[link(name = "CFNetwork", kind = "framework")]
    extern "C" {
        static kCFProxyTypeKey: CFStringRef;
        static kCFProxyHostNameKey: CFStringRef;
        static kCFProxyPortNumberKey: CFStringRef;
        static kCFProxyTypeNone: CFStringRef;
        static kCFProxyTypeSOCKS: CFStringRef;
        fn CFNetworkCopyProxiesForAutoConfigurationScript(script: CFStringRef, target: CFURLRef, error: *mut CFErrorRef) -> CFArrayRef;
    }

    /// What System Settings say, with a script or without; `None` when they can't be asked.
    pub fn settings() -> Option<Set> {
        let o = Command::new("/usr/sbin/scutil").arg("--proxy").output().ok()?;
        o.status.success().then(|| set_of_macos(&String::from_utf8_lossy(&o.stdout)))
    }

    /// A proxy script, and what it has said so far.
    pub struct Script {
        url: String,
        /// Its text, or that it couldn't be had, and when that was.
        text: Mutex<Option<(Instant, Option<String>)>>,
        said: Said,
    }

    impl Script {
        pub fn new(url: String) -> Script {
            Script { url: url.trim().to_string(), text: Mutex::default(), said: Said::default() }
        }

        /// The proxy for `u` (`Some(None)`: none), or `None` when the script can't say.
        pub fn proxy_for(&self, u: &url::Url) -> Answer {
            self.said.of(u, |site| {
                let r = self.text().and_then(|t| run(&t, site));
                if r.is_none() {
                    tracing::warn!("the computer's proxy script gave no answer for {site}");
                }
                r
            })
        }

        /// The script, fetched again every ten minutes; directly, since it is what names the proxy.
        fn text(&self) -> Option<String> {
            let mut t = self.text.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((at, text)) = &*t {
                if at.elapsed() < Duration::from_secs(if text.is_some() { 600 } else { 60 }) {
                    return text.clone();
                }
            }
            let o = Command::new("/usr/bin/curl").args(["-q", "-sfL", "--noproxy", "*", "--proto", "=http,https,file", "--max-time", "5", "--max-filesize", "1048576", "--url"]).arg(&self.url).output();
            let text = o.ok().filter(|o| o.status.success() && !o.stdout.is_empty()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
            *t = Some((Instant::now(), text.clone()));
            text
        }
    }

    /// Have the system run `script` for the address `site`.
    fn run(script: &str, site: &str) -> Answer {
        let script = CFString::new(script);
        let target = url_of(site)?;
        let mut error: CFErrorRef = std::ptr::null_mut();
        // SAFETY: both arguments live until the call is over; what it returns, and the error, are ours to
        // release, which the wrappers do.
        let list: CFArray<CFDictionary<CFString, CFType>> = unsafe {
            let list = CFNetworkCopyProxiesForAutoConfigurationScript(script.as_concrete_TypeRef(), target.as_concrete_TypeRef(), &mut error);
            if !error.is_null() {
                drop(CFError::wrap_under_create_rule(error));
            }
            if list.is_null() {
                return None;
            }
            TCFType::wrap_under_create_rule(list)
        };
        // SAFETY: constants of the framework.
        let key = |k: CFStringRef| unsafe { CFString::wrap_under_get_rule(k) };
        // Several are in the order to try them; the first it is.
        let first = list.get(0)?;
        let text = |k: CFStringRef| first.find(key(k)).and_then(|v| v.downcast::<CFString>()).map(|s| s.to_string());
        // SAFETY: as above.
        let (kind, host, none, socks) = unsafe { (text(kCFProxyTypeKey)?, text(kCFProxyHostNameKey), key(kCFProxyTypeNone).to_string(), key(kCFProxyTypeSOCKS).to_string()) };
        if kind == none {
            return Some(None);
        }
        // SAFETY: as above.
        let port = first.find(unsafe { key(kCFProxyPortNumberKey) }).and_then(|v| v.downcast::<CFNumber>()).and_then(|n| n.to_i64())?;
        Some(address(&format!("{}:{port}", host?), if kind == socks { "socks5h" } else { "http" }))
    }

    fn url_of(s: &str) -> Option<CFURL> {
        // SAFETY: the bytes live until the call is over, and the result is ours to release.
        unsafe {
            let u = core_foundation::url::CFURLCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, core_foundation::string::kCFStringEncodingUTF8, std::ptr::null());
            (!u.is_null()).then(|| CFURL::wrap_under_create_rule(u))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The script as the system runs it, from a file and asked for real.
        #[test]
        fn a_script_names_the_proxy_for_each_site() {
            let f = std::env::temp_dir().join(format!("reidm-pac-{}.pac", std::process::id()));
            std::fs::write(&f, r#"function FindProxyForURL(url, host) {
                if (isPlainHostName(host) || dnsDomainIs(host, ".lan")) return "DIRECT";
                if (shExpMatch(host, "*.socks.example")) return "SOCKS 10.0.0.2:1080";
                return "PROXY proxy.example:3128; DIRECT";
            }"#).unwrap();
            let s = Script::new(url::Url::from_file_path(&f).unwrap().to_string());
            let of = |u: &str| s.proxy_for(&url::Url::parse(u).unwrap());
            assert_eq!(of("https://files.example/a.iso"), Some(Some("http://proxy.example:3128".into())));
            assert_eq!(of("http://nas.lan/a"), Some(None));
            assert_eq!(of("https://x.socks.example/a"), Some(Some("socks5h://10.0.0.2:1080".into())));
            std::fs::write(&f, "this is no script (").unwrap();
            let bad = Script::new(url::Url::from_file_path(&f).unwrap().to_string());
            assert_eq!(bad.proxy_for(&url::Url::parse("http://a.example/").unwrap()), None);
            let _ = std::fs::remove_file(&f);
            assert_eq!(Script::new(url::Url::from_file_path(&f).unwrap().to_string()).proxy_for(&url::Url::parse("http://a.example/").unwrap()), None, "gone");
            assert!(settings().is_some());
        }
    }
}

#[cfg(windows)]
mod win {
    use super::{address, Answer, Said, Set};
    use windows_sys::Win32::Foundation::{GetLastError, GlobalFree};
    use windows_sys::Win32::Networking::WinHttp::*;

    /// The text at `p`, which WinHTTP allocated and which is freed here; none for a null one.
    fn take(p: *mut u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: WinHTTP's strings end with a NUL, and are the caller's to free with GlobalFree,
        // which is done once: `p` came straight from the structure it filled in.
        unsafe {
            let len = (0..).take_while(|i| *p.add(*i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            GlobalFree(p.cast());
            Some(s).filter(|s| !s.trim().is_empty())
        }
    }

    /// What the user's Internet settings say; `None` for no proxy.
    pub fn settings() -> Option<Set> {
        let mut c = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
        // SAFETY: a structure to be filled in, alive during the call.
        if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut c) } == 0 {
            return None;
        }
        let set = Set { script: take(c.lpszAutoConfigUrl), server: take(c.lpszProxy).unwrap_or_default(), except: take(c.lpszProxyBypass).unwrap_or_default() };
        (set.script.is_some() || !set.server.is_empty()).then_some(set)
    }

    /// A proxy script, which WinHTTP keeps, and what it has said so far.
    pub struct Script {
        /// WinHTTP's session, as a number: it may be used from any thread.
        session: usize,
        url: Vec<u16>,
        said: Said,
    }

    impl Script {
        pub fn new(url: String) -> Option<Script> {
            let agent: Vec<u16> = "reIDM\0".encode_utf16().collect();
            // SAFETY: a NUL-terminated name that outlives the call; the other pointers may be null.
            let session = unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0) };
            if session.is_null() {
                return None;
            }
            // SAFETY: the session was just opened.
            unsafe { WinHttpSetTimeouts(session, 5_000, 5_000, 5_000, 5_000) };
            Some(Script { session: session as usize, url: url.trim().encode_utf16().chain([0]).collect(), said: Said::default() })
        }

        /// The proxy for `u` (`Some(None)`: none), or `None` when the script can't say.
        pub fn proxy_for(&self, u: &url::Url) -> Answer {
            self.said.of(u, |site| self.ask(site))
        }

        fn ask(&self, site: &str) -> Answer {
            let site16: Vec<u16> = site.encode_utf16().chain([0]).collect();
            let mut o = WINHTTP_AUTOPROXY_OPTIONS { dwFlags: WINHTTP_AUTOPROXY_CONFIG_URL, lpszAutoConfigUrl: self.url.as_ptr(), ..Default::default() };
            let mut info = WINHTTP_PROXY_INFO::default();
            // SAFETY: the session is open for as long as `self`, which outlives the call, as do the
            // NUL-terminated texts and both structures.
            let mut ask = || unsafe {
                if WinHttpGetProxyForUrl(self.session as *mut _, site16.as_ptr(), &mut o, &mut info) != 0 {
                    return Ok(());
                }
                Err(GetLastError())
            };
            let mut r = ask();
            // The server that has the script wants to know who is asking.
            if r == Err(ERROR_WINHTTP_LOGIN_FAILURE) {
                o.fAutoLogonIfChallenged = 1;
                // SAFETY: as above.
                r = unsafe { if WinHttpGetProxyForUrl(self.session as *mut _, site16.as_ptr(), &mut o, &mut info) != 0 { Ok(()) } else { Err(GetLastError()) } };
            }
            if let Err(e) = r {
                tracing::warn!("the computer's proxy script gave no answer for {site} (WinHTTP error {e})");
                return None;
            }
            let proxy = take(info.lpszProxy);
            take(info.lpszProxyBypass);
            if info.dwAccessType != WINHTTP_ACCESS_TYPE_NAMED_PROXY {
                return Some(None);
            }
            // Several are in the order to try them; the first it is.
            Some(proxy.and_then(|p| p.split([';', ' ']).find_map(|p| address(p, "http"))))
        }
    }

    impl Drop for Script {
        fn drop(&mut self) {
            // SAFETY: opened by `new`, and closed once.
            unsafe { WinHttpCloseHandle(self.session as *mut _) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_macos_says_of_a_script() {
        let said = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n    1 : 169.254/16\n  }\n  ExcludeSimpleHostnames : 1\n  HTTPEnable : 1\n  HTTPPort : 8080\n  HTTPProxy : web.lan\n  HTTPSEnable : 0\n  HTTPSPort : 1\n  HTTPSProxy : old.lan\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : http://wpad.lan/proxy.pac?a=1 : 2\n}\n";
        let s = set_of_macos(said);
        assert_eq!((s.script.as_deref(), s.server.as_str()), (Some("http://wpad.lan/proxy.pac?a=1 : 2"), "http=web.lan:8080"));
        assert!(s.excepts("printer.local") && s.excepts("nas") && s.excepts("localhost") && !s.excepts("files.example"));
        assert_eq!(set_of_macos(&said.replace("ProxyAutoConfigEnable : 1", "ProxyAutoConfigEnable : 0")).script, None);
        assert_eq!(set_of_macos("<dictionary> {\n}\n"), Set::default());
    }

    #[test]
    fn a_proxy_of_the_environment_is_known_by_its_variable_and_without_its_password() {
        let ask = |vars: &[(&str, &str)], url: &str| named_in(|v| vars.iter().find(|(n, _)| *n == v).map(|(_, v)| v.to_string()), url);
        let some = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        let both = [("HTTPS_PROXY", "http://me:secret@127.0.0.1:7890"), ("all_proxy", "socks5://10.0.0.1:1080"), ("NO_PROXY", "lan, .corp.example")];
        assert_eq!(ask(&both, "https://a.example/x"), some("HTTPS_PROXY", "127.0.0.1:7890"));
        assert_eq!(ask(&both, "http://a.example/x"), some("all_proxy", "10.0.0.1:1080"));
        assert_eq!((ask(&both, "https://files.corp.example/x"), ask(&both, "https://nas.lan/")), (None, None));
        assert_eq!(ask(&[("HTTPS_PROXY", "")], "https://a.example/x"), None);
        assert_eq!(ask(&[("ALL_PROXY", "p:1"), ("no_proxy", "*")], "https://a.example/x"), None);
    }

    #[test]
    fn macos_says_whether_a_proxy_is_on() {
        assert!(none_of_macos("<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n  }\n  FTPPassive : 1\n  HTTPEnable : 0\n}\n"));
        assert!(!none_of_macos("<dictionary> {\n  HTTPSEnable : 1\n  HTTPSProxy : 10.0.0.1\n}\n"));
        assert!(!none_of_macos("<dictionary> {\n  ProxyAutoConfigEnable : 1\n}\n"));
        assert!(!none_of_macos(""), "it didn't answer");
    }

    #[test]
    fn the_systems_proxy_is_read_as_windows_writes_it() {
        let ask = |server: &str, except: &str, u: &str| Set { script: None, server: server.into(), except: except.into() }.fixed(&url::Url::parse(u).unwrap());
        let some = |s: &str| Some(s.to_string());
        assert_eq!(ask("proxy:8080", "", "https://a.example/x"), some("http://proxy:8080"));
        assert_eq!(ask("http://proxy:8080/", "", "https://a.example/x"), some("http://proxy:8080"));
        let each = "http=one:80;https=two:81;ftp=three:82;socks=four:1080";
        assert_eq!((ask(each, "", "http://a.b/"), ask(each, "", "https://a.b/")), (some("http://one:80"), some("http://two:81")));
        assert_eq!(ask("socks=four:1080", "", "https://a.b/"), some("socks5h://four:1080"));
        assert_eq!(ask("http=one:80", "", "https://a.b/"), None);
        assert_eq!(ask("", "", "https://a.b/"), None);
        let except = "<local>;*.corp.example; 192.168.*;https://bank.example;10.0.0.7";
        for direct in ["http://nas/x", "http://files.corp.example/", "http://192.168.1.20/", "https://bank.example/", "http://10.0.0.7:8080/"] {
            assert_eq!(ask("proxy:8080", except, direct), None, "{direct}");
        }
        for through in ["http://corp.example.org/", "http://10.0.0.70/", "http://a.example/"] {
            assert!(ask("proxy:8080", except, through).is_some(), "{through}");
        }
        for own in ["http://127.0.0.1:61000/", "http://localhost/", "http://[::1]/"] {
            assert_eq!(ask("proxy:8080", "", own), None, "{own}");
        }
    }
}
