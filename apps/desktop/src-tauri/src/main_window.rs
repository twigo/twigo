//! The main window: built in `setup` once the log is open and the app's state
//! is managed, before the core's duties start, and kept on the app's own pages.

use tauri::{App, Runtime, Theme, Url, WebviewWindowBuilder};
use twigo_ipc::ColorTheme;

/// Tauri's origin for the bundle: a custom scheme everywhere but Windows
/// (tauri 2.12.7, `protocol::origin`).
const BUNDLE: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

/// `windows[0]` of the config, which has `"create": false`, so that a window
/// that cannot be built fails inside `setup` and the panic's record reaches
/// the log. It is built in `theme`, so that its first paint is in the
/// person's choice (tao 0.38.0 sets the app's appearance on macOS).
pub fn build<R: Runtime>(app: &App<R>, theme: ColorTheme) -> tauri::Result<()> {
    let config = app.config();
    let dev_server = config.build.dev_url.as_ref().filter(|_| tauri::is_dev());
    let pages = pages(dev_server);
    WebviewWindowBuilder::from_config(app.handle(), &config.app.windows[0])?
        .theme(window_theme(theme))
        .on_navigation(move |url| is_app_page(url, &pages))
        .build()?;
    Ok(())
}

fn window_theme(theme: ColorTheme) -> Option<Theme> {
    match theme {
        ColorTheme::System => None,
        ColorTheme::Light => Some(Theme::Light),
        ColorTheme::Dark => Some(Theme::Dark),
    }
}

fn pages(dev_server: Option<&Url>) -> Vec<Url> {
    let bundle = Url::parse(BUNDLE).expect("the bundle's origin is a URL");
    std::iter::once(bundle).chain(dev_server.cloned()).collect()
}

/// Whether `url` is served from the origin of one of `pages`. It runs in the
/// system's navigation callback, for every frame (wry 0.57.1,
/// `navigation_policy`), so it never panics.
///
/// `Url::origin` is opaque for a custom scheme, so the parts are compared.
fn is_app_page(url: &Url, pages: &[Url]) -> bool {
    let own = pages.iter().any(|page| {
        page.scheme() == url.scheme() && page.host() == url.host() && page.port() == url.port()
    });
    if !own {
        tracing::warn!(
            scheme = url.scheme(),
            host = url.host_str(),
            "refused a navigation away from the app"
        );
    }
    own
}

#[cfg(test)]
mod tests {
    use tauri::Manager;

    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn the_first_window_of_the_config_is_built_as_main() {
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context
            .config_mut()
            .app
            .windows
            .push(tauri::utils::config::WindowConfig {
                create: false,
                ..Default::default()
            });
        let app = tauri::test::mock_builder().build(context).unwrap();
        assert!(app.get_webview_window("main").is_none());
        build(&app, ColorTheme::System).unwrap();
        assert!(app.get_webview_window("main").is_some());
    }

    #[test]
    fn the_window_takes_the_theme_the_file_sets_and_the_system_s_for_none() {
        assert_eq!(window_theme(ColorTheme::System), None);
        assert_eq!(window_theme(ColorTheme::Light), Some(Theme::Light));
        assert_eq!(window_theme(ColorTheme::Dark), Some(Theme::Dark));
    }

    fn refused(pages: &[Url], urls: &[&str]) {
        for page in urls {
            assert!(!is_app_page(&url(page), pages), "{page}");
        }
    }

    #[test]
    fn a_production_window_stays_on_the_bundle() {
        let bundle = BUNDLE.to_owned();
        let pages = pages(None);
        for page in [format!("{bundle}/"), format!("{bundle}/?a#b")] {
            assert!(is_app_page(&url(&page), &pages), "{page}");
        }
        refused(
            &pages,
            &[
                "https://example.com/",
                "http://localhost:1420/",
                "tauri://localhost.example.com/",
                "tauri://localhost:1/",
                "file:///etc/passwd",
                "data:text/html,x",
                "blob:tauri://localhost/1",
                "about:blank",
            ],
        );
    }

    #[test]
    fn a_development_window_stays_on_the_bundle_and_the_dev_server() {
        let pages = pages(Some(&url("http://localhost:1420")));
        for page in [
            format!("{BUNDLE}/"),
            "http://localhost:1420/".to_owned(),
            "http://localhost:1420/src/main.tsx?t=1#b".to_owned(),
        ] {
            assert!(is_app_page(&url(&page), &pages), "{page}");
        }
        refused(
            &pages,
            &[
                "https://localhost:1420/",
                "http://localhost:1421/",
                "http://localhost/",
                "http://localhost.example.com:1420/",
                "http://localhost:1420@example.com/",
                "https://example.com/",
            ],
        );
    }

    #[test]
    fn a_refused_navigation_leaves_one_line_with_its_host_and_none_of_its_query() {
        let events = twigo_log::capture();
        assert!(!is_app_page(
            &url("https://example.com/path?token=hunter2#frag"),
            &pages(None)
        ));
        let lines = events.lines();
        let [event] = &lines[..] else {
            panic!("one event for one refusal: {lines:?}");
        };
        assert_eq!(event["level"], "WARN");
        assert_eq!(event["fields"]["scheme"], "https");
        assert_eq!(event["fields"]["host"], "example.com");
        assert!(!event.to_string().contains("hunter2"), "{event}");
    }
}
