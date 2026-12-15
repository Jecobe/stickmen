//! Moving the real cursor through the XDG RemoteDesktop portal (ported from
//! cursor_control.py). KDE asks for permission once (a restore token remembers
//! it). Only relative pointer motion is ever sent: no clicks, no keys.
use ashpd::desktop::remote_desktop::{DeviceType, NotifyPointerMotionOptions, RemoteDesktop, SelectDevicesOptions, StartOptions};
use ashpd::desktop::{CreateSessionOptions, PersistMode, Session};
use tokio::sync::mpsc;

use crate::app::Msg;

pub enum Cmd {
    Start(Option<String>),
    Stop,
    Move(f64, f64),
}

pub fn spawn(rt: &tokio::runtime::Handle, events: calloop::channel::Sender<Msg>) -> mpsc::UnboundedSender<Cmd> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Cmd>();
    rt.spawn(async move {
        if let Ok(id) = ashpd::AppID::try_from("stickmen-rs") {
            let _ = ashpd::register_host_app(id).await;
        }
        let mut sess: Option<(RemoteDesktop, Session<RemoteDesktop>)> = None;
        let state = |s: &'static str| {
            let _ = events.send(Msg::PortalState(s));
        };
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Cmd::Start(token) => {
                    if sess.is_some() {
                        continue;
                    }
                    state("asking");
                    match start(token).await {
                        Ok((rd, s, tok)) => {
                            if let Some(t) = tok {
                                let _ = events.send(Msg::PortalToken(t));
                            }
                            sess = Some((rd, s));
                            state("ready");
                        }
                        Err(denied) => state(if denied { "denied" } else { "error" }),
                    }
                }
                Cmd::Stop => {
                    if let Some((_, s)) = sess.take() {
                        let _ = s.close().await;
                    }
                    state("off");
                }
                Cmd::Move(dx, dy) => {
                    // merge whatever else is queued into one motion
                    let (mut dx, mut dy) = (dx, dy);
                    while let Ok(Cmd::Move(a, b)) = rx.try_recv() {
                        dx += a;
                        dy += b;
                    }
                    if let Some((rd, s)) = &sess {
                        if rd.notify_pointer_motion(s, dx, dy, NotifyPointerMotionOptions::default()).await.is_err() {
                            sess = None;
                            state("off");
                        }
                    }
                }
            }
        }
    });
    tx
}

/// Err(true) = the user said no, Err(false) = something else went wrong.
async fn start(token: Option<String>) -> Result<(RemoteDesktop, Session<RemoteDesktop>, Option<String>), bool> {
    let rd = RemoteDesktop::new().await.map_err(|_| false)?;
    let s = rd.create_session(CreateSessionOptions::default()).await.map_err(|_| false)?;
    let opts = SelectDevicesOptions::default()
        .set_devices(DeviceType::POINTER)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token(token.as_deref());
    rd.select_devices(&s, opts).await.map_err(|_| false)?.response().map_err(|_| true)?;
    let resp = rd.start(&s, None, StartOptions::default()).await.map_err(|_| false)?.response().map_err(|_| true)?;
    if !resp.devices().contains(DeviceType::POINTER) {
        return Err(true);
    }
    let tok = resp.restore_token().map(|t| t.to_string());
    Ok((rd, s, tok))
}
