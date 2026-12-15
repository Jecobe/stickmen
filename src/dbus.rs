//! D-Bus: the service the KWin script feeds (and that the tray, settings window
//! and CLI send commands to), loading the KWin script, and the single-instance
//! check.
use futures_channel::oneshot;
use zbus::{connection, interface, Connection};

use crate::app::Msg;

pub const SERVICE: &str = "local.stickmenrs";
pub const IFACE: &str = "local.stickmenrs.Feed";
pub const SCRIPT_NAME: &str = "stickmenrs-feed";

struct Feed {
    tx: calloop::channel::Sender<Msg>,
}

#[interface(name = "local.stickmenrs.Feed")]
impl Feed {
    #[zbus(name = "feed")]
    async fn feed(&self, payload: String) -> i32 {
        let _ = self.tx.send(Msg::Feed(payload));
        1
    }

    #[zbus(name = "command")]
    async fn command(&self, cmd: String) -> String {
        let (s, r) = oneshot::channel();
        if self.tx.send(Msg::Command(cmd, Some(s))).is_err() {
            return "not running".into();
        }
        r.await.unwrap_or_else(|_| "?".into())
    }

    #[zbus(name = "pid")]
    async fn pid(&self) -> i32 {
        std::process::id() as i32
    }
}

/// Ask an already running instance to do something. None if there isn't one.
pub async fn ask_running(cmd: &str) -> Option<String> {
    let conn = Connection::session().await.ok()?;
    let reply = conn.call_method(Some(SERVICE), "/", Some(IFACE), "command", &(cmd,)).await.ok()?;
    reply.body().deserialize::<String>().ok()
}

pub async fn serve(tx: calloop::channel::Sender<Msg>) -> zbus::Result<Connection> {
    connection::Builder::session()?
        .serve_at("/", Feed { tx })?
        .name(SERVICE)?
        .build()
        .await
}

async fn scripting(conn: &Connection, method: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) -> zbus::Result<()> {
    conn.call_method(Some("org.kde.KWin"), "/Scripting", Some("org.kde.kwin.Scripting"), method, body).await.map(|_| ())
}

pub async fn load_kwin_script(conn: &Connection, path: &str) -> zbus::Result<()> {
    let _ = scripting(conn, "unloadScript", &(SCRIPT_NAME,)).await;
    scripting(conn, "loadScript", &(path, SCRIPT_NAME)).await?;
    scripting(conn, "start", &()).await
}

pub async fn unload_kwin_script(conn: &Connection) {
    let _ = scripting(conn, "unloadScript", &(SCRIPT_NAME,)).await;
}
