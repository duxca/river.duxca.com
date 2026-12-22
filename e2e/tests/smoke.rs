use anyhow::{Context, Result};
use fantoccini::{Client, ClientBuilder, Locator};
use serde_json::{Map, json};

fn env_url(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

async fn new_client() -> Result<Client> {
    let webdriver_url = env_url("WEBDRIVER_URL", "http://127.0.0.1:9515");
    let mut caps = Map::new();
    caps.insert(
        "goog:chromeOptions".to_string(),
        json!({
            "args": [
                "--headless=new",
                "--no-sandbox",
                "--disable-dev-shm-usage",
                "--window-size=1280,900"
            ]
        }),
    );
    ClientBuilder::native()
        .capabilities(caps)
        .connect(&webdriver_url)
        .await
        .with_context(|| format!("failed to connect to WebDriver at {webdriver_url}"))
}

async fn body_text(client: &Client) -> Result<String> {
    client
        .find(Locator::Css("body"))
        .await?
        .text()
        .await
        .context("body text is missing")
}

async fn wait_for_body_text(client: &Client, text: &str) -> Result<String> {
    let mut body = String::new();
    for _ in 0..40 {
        body = body_text(client).await.unwrap_or_default();
        if body.contains(text) {
            return Ok(body);
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    anyhow::bail!(
        "body did not contain {text:?}; url={} body={body}",
        client.current_url().await?
    );
}

async fn wait_for_body_state(client: &Client, text: &str, present: bool) -> Result<bool> {
    for _ in 0..16 {
        if body_text(client).await.unwrap_or_default().contains(text) == present {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    Ok(false)
}

async fn login_with_fake_github(client: &Client, server_url: &str) -> Result<()> {
    client.goto(&format!("{server_url}/login")).await?;
    client
        .find(Locator::Css("form[action='/login/github'] button"))
        .await?
        .click()
        .await?;
    wait_for_body_text(client, "ログイン済み").await?;
    Ok(())
}

#[tokio::test]
async fn server_home_shows_public_login_choice() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    client.goto(&server_url).await?;
    let body = body_text(&client).await?;

    assert!(body.contains("river.duxca.com"));
    assert!(body.contains("Facebook"));
    assert!(!body.contains("Login with GitHub"));
    assert!(!body.contains("Provider status"));
    assert!(!body.contains("version"));
    assert!(client.find(Locator::Css("a[href='/app']")).await.is_err());
    assert!(client.find(Locator::Css("a[href='/login']")).await.is_err());
    assert!(
        client
            .find(Locator::Css("a[href='/version']"))
            .await
            .is_err()
    );

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn login_page_shows_provider_buttons() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    client.goto(&format!("{server_url}/login")).await?;
    let body = body_text(&client).await?;

    assert!(body.contains("GitHub"));
    assert!(body.contains("Facebook"));

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn unknown_path_returns_not_found() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    client.goto(&format!("{server_url}/unknown-path")).await?;
    let status = client
        .execute(
            "return window.performance.getEntriesByType('navigation')[0].responseStatus",
            vec![],
        )
        .await?;
    let body = body_text(&client).await?;

    assert_eq!(status.as_u64(), Some(404));
    assert!(body.contains("404 not found"));

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn fake_facebook_login_creates_regular_user() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    client.goto(&server_url).await?;
    client
        .find(Locator::Css("form[action='/login/facebook'] button"))
        .await?
        .click()
        .await?;

    let mut body = String::new();
    for _ in 0..40 {
        body = body_text(&client).await.unwrap_or_default();
        if body.contains("ログイン済み") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert!(
        body.contains("ログイン済み"),
        "url={} body={body}",
        client.current_url().await?
    );
    assert!(body.contains("fake-facebook-user"));
    assert!(body.contains("Role"));
    assert!(body.contains("1"));
    assert!(!body.contains("管理画面"));
    assert!(
        client
            .find(Locator::Css("form[action='/login/github'] button"))
            .await
            .is_err()
    );

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn fake_github_login_creates_session() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    let body = body_text(&client).await?;
    assert!(body.contains("fake-github-user"));
    assert!(body.contains("Role"));
    assert!(body.contains("0"));
    assert!(body.contains("管理画面"));
    assert!(!body.contains("Manage connections"));
    assert!(
        client
            .find(Locator::Css("form[action='/login/github'] button"))
            .await
            .is_err()
    );

    client.goto(&format!("{server_url}/login")).await?;
    let body = body_text(&client).await?;
    assert_eq!(
        client.current_url().await?.as_str(),
        &format!("{server_url}/")
    );
    assert!(body.contains("ログイン済み"));
    assert!(body.contains("fake-github-user"));
    assert!(body.contains("Connect Facebook"));
    assert!(!body.contains("Manage connections"));

    client.goto(&format!("{server_url}/app")).await?;
    assert_eq!(client.title().await?, "river.duxca.com Leptos map");

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn map_layers_and_mobile_layout_work_after_login() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    client.goto(&format!("{server_url}/app")).await?;

    let options = client
        .execute(
            "return Array.from(document.querySelectorAll('select option')).map((option) => option.textContent)",
            vec![],
        )
        .await?;
    let options = options
        .as_array()
        .context("layer selector options should be an array")?;
    for label in [
        "地理院タイル",
        "赤色立体図",
        "OpenStreetMap",
        "陰影起伏図",
        "白地図",
        "航空写真",
    ] {
        assert!(
            options.iter().any(|option| option.as_str() == Some(label)),
            "missing layer option {label:?}: {options:?}"
        );
    }

    client
        .find(Locator::Css("select"))
        .await?
        .select_by_value("red-relief")
        .await?;
    let red_relief = client
        .execute(
            "return {
                value: document.querySelector('select')?.value,
                tiles: Array.from(document.querySelectorAll('img.leaflet-tile')).map((tile) => tile.src),
            }",
            vec![],
        )
        .await?;
    assert_eq!(red_relief["value"].as_str(), Some("red-relief"));
    let tiles = red_relief["tiles"]
        .as_array()
        .context("red relief tiles should be an array")?;
    assert!(
        tiles.iter().any(|tile| tile
            .as_str()
            .is_some_and(|src| src.contains("/xyz/sekishoku/"))),
        "red relief tile was not requested: {tiles:?}"
    );

    client.set_window_rect(0, 0, 390, 844).await?;
    let layout = client
        .execute(
            "const map = document.querySelector('.leaflet-container')?.getBoundingClientRect();
             const app = document.querySelector('.app-shell')?.getBoundingClientRect();
             return {
                mapWidth: map?.width,
                appWidth: app?.width,
                viewportWidth: window.innerWidth,
                layerLabel: document.querySelector('.map-controls label:first-child')?.getBoundingClientRect().width,
             }",
            vec![],
        )
        .await?;
    let viewport_width = layout["viewportWidth"]
        .as_f64()
        .context("viewportWidth should be numeric")?;
    let map_width = layout["mapWidth"]
        .as_f64()
        .context("mapWidth should be numeric")?;
    let app_width = layout["appWidth"]
        .as_f64()
        .context("appWidth should be numeric")?;
    let layer_label_width = layout["layerLabel"]
        .as_f64()
        .context("layerLabel should be numeric")?;

    assert!(
        map_width <= viewport_width,
        "map overflows viewport: {layout}"
    );
    assert!(
        app_width <= viewport_width,
        "app overflows viewport: {layout}"
    );
    assert!(
        layer_label_width >= viewport_width - 40.0,
        "layer selector should have enough mobile width: {layout}"
    );

    client.close().await?;
    Ok(())
}

async fn wait_for_river_lines(client: &Client, stroke: &str, visible: bool) -> Result<()> {
    let mut count = 0;
    for _ in 0..40 {
        count = client
            .execute(
                "return document.querySelectorAll(`.leaflet-container path[stroke=\"${arguments[0]}\"]`).length",
                vec![stroke.into()],
            )
            .await?
            .as_u64()
            .unwrap_or_default();
        if (count > 0) == visible {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    anyhow::bail!("river lines {stroke} visible={visible} expected, found {count} paths");
}

#[tokio::test]
async fn river_lines_render_and_toggle_after_login() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    client.goto(&format!("{server_url}/app")).await?;
    wait_for_river_lines(&client, "#2563eb", true).await?;

    client
        .find(Locator::XPath("//label[span='河川ライン']/input"))
        .await?
        .click()
        .await?;
    wait_for_river_lines(&client, "#2563eb", false).await?;

    client.close().await?;
    Ok(())
}

/// Clicks rendered paths (given stroke) until one opens a popup with text,
/// proving that path has a popup to lose during editing, and remembers the
/// path element for later clicks. Returns the popup's text, or "" if none.
/// The proof must go through the element, not stored coordinates: opening a
/// popup auto-pans the map, which invalidates earlier screen positions.
async fn stash_popup_path(client: &Client, stroke: &str) -> Result<String> {
    let text = client
        .execute(
            r#"const container = document.querySelector('.leaflet-container');
               const bounds = container.getBoundingClientRect();
               const paths = document.querySelectorAll('.leaflet-container path[stroke="' + arguments[0] + '"]');
               const fire = (target, x, y) => {
                   const init = { bubbles: true, cancelable: true, clientX: x, clientY: y, view: window };
                   target.dispatchEvent(new MouseEvent('mousedown', init));
                   target.dispatchEvent(new MouseEvent('mouseup', init));
                   target.dispatchEvent(new MouseEvent('click', init));
               };
               for (const path of paths) {
                   const ctm = path.getScreenCTM();
                   if (!ctm) continue;
                   const total = path.getTotalLength();
                   for (let i = 0; i <= 40; i++) {
                       const pt = path.getPointAtLength((total * i) / 40);
                       const x = ctm.a * pt.x + ctm.c * pt.y + ctm.e;
                       const y = ctm.b * pt.x + ctm.d * pt.y + ctm.f;
                       if (x < bounds.left + 2 || x > bounds.right - 2 || y < bounds.top + 2 || y > bounds.bottom - 2) continue;
                       const target = document.elementFromPoint(x, y);
                       if (target !== path) continue;
                       fire(target, x, y);
                       const content = document.querySelector('.leaflet-popup-content');
                       const text = content ? content.textContent : '';
                       if (text && text.trim()) {
                           // Left open on purpose: the caller closes it in a
                           // separate step and verifies it is gone. Closing it
                           // inside this same script execution did not take.
                           window.__riverProofPath = path;
                           return text;
                       }
                       document.querySelector('.leaflet-popup-close-button')?.click();
                       break;
                   }
               }
               return '';"#,
            vec![stroke.into()],
        )
        .await?;
    Ok(text.as_str().unwrap_or_default().to_string())
}

/// Clicks a fresh on-screen point of the path remembered by stash_popup_path;
/// the point is recomputed from the element, so map pans in between do not
/// matter. Returns false when the element is gone (its layer was replaced).
/// With require_path_target, only points where the hit target is the path
/// itself are clicked (for clicks outside editing mode, where the path is
/// interactive); editing-mode clicks go through the path to the map instead.
async fn click_stashed_path(client: &Client, require_path_target: bool) -> Result<bool> {
    let clicked = client
        .execute(
            r#"const path = window.__riverProofPath;
               if (!path || !document.contains(path)) return false;
               const container = document.querySelector('.leaflet-container');
               const bounds = container.getBoundingClientRect();
               const ctm = path.getScreenCTM();
               if (!ctm) return false;
               const total = path.getTotalLength();
               for (let i = 0; i <= 40; i++) {
                   const pt = path.getPointAtLength((total * i) / 40);
                   const x = ctm.a * pt.x + ctm.c * pt.y + ctm.e;
                   const y = ctm.b * pt.x + ctm.d * pt.y + ctm.f;
                   if (x < bounds.left + 2 || x > bounds.right - 2 || y < bounds.top + 2 || y > bounds.bottom - 2) continue;
                   const target = document.elementFromPoint(x, y);
                   if (!target) continue;
                   if (arguments[0] && target !== path) continue;
                   const init = { bubbles: true, cancelable: true, clientX: x, clientY: y, view: window };
                   target.dispatchEvent(new MouseEvent('mousedown', init));
                   target.dispatchEvent(new MouseEvent('mouseup', init));
                   target.dispatchEvent(new MouseEvent('click', init));
                   return true;
               }
               return false;"#,
            vec![require_path_target.into()],
        )
        .await?;
    Ok(clicked.as_bool().unwrap_or(false))
}

async fn popup_count(client: &Client) -> Result<u64> {
    let count = client
        .execute(
            "return document.querySelectorAll('.leaflet-popup').length",
            vec![],
        )
        .await?;
    Ok(count.as_u64().unwrap_or_default())
}

async fn close_popup(client: &Client) -> Result<()> {
    client
        .execute(
            "document.querySelector('.leaflet-popup-close-button')?.click(); return true;",
            vec![],
        )
        .await?;
    Ok(())
}

async fn wait_for_popup(client: &Client, open: bool) -> Result<bool> {
    for _ in 0..20 {
        if (popup_count(client).await? > 0) == open {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    Ok(false)
}

/// Closes the proof popup left open by stash_popup_path and verifies it is
/// gone, so later clicks cannot land on the popup instead of the map.
async fn close_proof_popup(client: &Client) -> Result<()> {
    close_popup(client).await?;
    assert!(
        wait_for_popup(client, false).await?,
        "the proof popup did not close"
    );
    Ok(())
}

async fn popup_text(client: &Client) -> Result<String> {
    let text = client
        .execute(
            "const c = document.querySelector('.leaflet-popup-content'); return c ? c.textContent : '';",
            vec![],
        )
        .await?;
    Ok(text.as_str().unwrap_or_default().to_string())
}

#[tokio::test]
async fn editing_click_on_river_line_adds_draft_point() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    client.goto(&format!("{server_url}/app")).await?;
    wait_for_river_lines(&client, "#2563eb", true).await?;
    let name = stash_popup_path(&client, "#2563eb").await?;
    assert!(!name.is_empty(), "no river path with a popup found");
    close_proof_popup(&client).await?;

    client
        .find(Locator::XPath("//button[normalize-space()='経路編集']"))
        .await?
        .click()
        .await?;
    wait_for_body_text(&client, "編集モード").await?;

    assert!(
        click_stashed_path(&client, false).await?,
        "the proven river path is gone"
    );
    assert_eq!(
        popup_count(&client).await?,
        0,
        "a popup opened instead of adding a point"
    );
    wait_for_body_text(&client, "1 点").await?;

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn waypoint_click_on_river_line_and_popup_restoration() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    client.goto(&format!("{server_url}/app")).await?;
    wait_for_river_lines(&client, "#2563eb", true).await?;
    let name = stash_popup_path(&client, "#2563eb").await?;
    assert!(!name.is_empty(), "no river path with a popup found");
    close_proof_popup(&client).await?;

    client
        .find(Locator::XPath("//button[normalize-space()='地点指定']"))
        .await?
        .click()
        .await?;
    wait_for_body_text(&client, "地点指定モード").await?;

    assert!(
        click_stashed_path(&client, false).await?,
        "the proven river path is gone"
    );
    assert_eq!(
        popup_count(&client).await?,
        0,
        "a popup opened instead of placing the waypoint"
    );
    wait_for_body_text(&client, "地点:").await?;

    // Leaving edit mode restores the same river's popup on the same path.
    // The click-through is lifted by a reactive effect, so retry the click
    // until it lands on the path again instead of racing the effect.
    client
        .find(Locator::XPath("//button[normalize-space()='クリア']"))
        .await?
        .click()
        .await?;
    let mut restored = false;
    for _ in 0..20 {
        if popup_count(&client).await? > 0 {
            restored = true;
            break;
        }
        click_stashed_path(&client, true).await?;
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert!(
        restored,
        "river popup did not come back after editing ended"
    );
    assert_eq!(
        popup_text(&client).await?,
        name,
        "a different popup came back after editing ended"
    );

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn editing_click_on_all_river_line_adds_draft_point() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    client.goto(&format!("{server_url}/app")).await?;
    client
        .wait()
        .for_element(Locator::Css(".leaflet-container"))
        .await?;
    client
        .find(Locator::XPath("//label[span='全河川']/input"))
        .await?
        .click()
        .await?;
    wait_for_river_lines(&client, "#0e7490", true).await?;

    // The proof popup's auto-pan can make the layer refresh and replace the
    // proven element at any moment, so the whole sequence (prove a path
    // outside editing mode, enter editing, click it) is retried as a unit.
    // Re-proving must happen outside editing mode: a layer loaded while
    // editing is active is click-through, so its paths open no popup.
    let mut point_added = false;
    for _ in 0..3 {
        let name = stash_popup_path(&client, "#0e7490").await?;
        assert!(!name.is_empty(), "no all-rivers path with a popup found");
        close_proof_popup(&client).await?;

        client
            .find(Locator::XPath("//button[normalize-space()='経路編集']"))
            .await?
            .click()
            .await?;
        wait_for_body_text(&client, "編集モード").await?;

        if click_stashed_path(&client, false).await? {
            // A dispatched click is decisive: both assertions are mandatory
            // for this attempt, so a swallowed click cannot be retried away.
            assert_eq!(
                popup_count(&client).await?,
                0,
                "a popup opened instead of adding a point"
            );
            wait_for_body_text(&client, "1 点").await?;
            point_added = true;
            break;
        }
        // No click was dispatched: the proven element raced the layer
        // replacement. Leave editing mode and prove a fresh path.
        client
            .find(Locator::XPath("//button[normalize-space()='クリア']"))
            .await?
            .click()
            .await?;
        assert!(
            wait_for_body_state(&client, "編集モード", false).await?,
            "editing mode did not end between attempts"
        );
    }
    assert!(point_added, "no attempt managed to add a draft point");

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn all_river_lines_render_and_toggle_after_login() -> Result<()> {
    let server_url = env_url("SERVER_URL", "http://127.0.0.1:18080");
    let client = new_client().await?;

    login_with_fake_github(&client, &server_url).await?;
    client.goto(&format!("{server_url}/app")).await?;
    // The map only mounts after hydration, so the toggle is live from here on.
    client
        .wait()
        .for_element(Locator::Css(".leaflet-container"))
        .await?;
    let toggle = Locator::XPath("//label[span='全河川']/input");
    client.find(toggle).await?.click().await?;
    wait_for_river_lines(&client, "#0e7490", true).await?;

    client.find(toggle).await?.click().await?;
    wait_for_river_lines(&client, "#0e7490", false).await?;

    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn leptos_app_loads_browser_bundle() -> Result<()> {
    let frontend_url = env_url("FRONTEND_URL", "http://127.0.0.1:18080/app");
    let client = new_client().await?;

    client.goto(&frontend_url).await?;

    assert_eq!(client.title().await?, "river.duxca.com Leptos map");

    let source = client.source().await?;
    assert!(source.contains("/app/pkg/frontend"));

    client.close().await?;
    Ok(())
}
