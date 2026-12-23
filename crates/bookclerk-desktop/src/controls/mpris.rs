//! The media controls of Linux desktops: MPRIS on the session D-Bus.
//!
//! [`Controls`] only queues what to show. A task on the player's runtime
//! owns the MPRIS server and applies the updates in order, so neither the
//! main thread nor the page waits for the bus.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bookclerk_config::task::{fail_pass, pass_span, spawn_service};
use bookclerk_window_policy::media_controls::{self, Loaded, Seek, TRACK};
use mpris_server::zbus::{self, fdo};
use mpris_server::{
    LoopStatus, Metadata, PlaybackRate, PlaybackStatus, PlayerInterface, Property, RootInterface,
    Server, Time, TrackId, Volume,
};
use tauri::AppHandle;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tracing::Instrument as _;

use super::{Button, Direction, NowPlaying, Playback, DISPLAY_NAME};

/// The end of the bus name: `org.mpris.MediaPlayer2.bookclerk`.
const BUS_NAME: &str = "bookclerk";

/// Name of the service that owns the MPRIS server, on its spans.
const SERVICE: &str = "desktop.media_controls";

/// Something new to show.
#[derive(Debug)]
enum Update {
    /// What is playing.
    Describe(NowPlaying),
    /// Playing or paused, and where.
    Playback(Playback),
}

/// The system's media controls.
pub struct Controls {
    /// What to show next; the server's task applies it.
    updates: mpsc::UnboundedSender<Update>,
}

impl Controls {
    /// Serves the controls from a task on `runtime` and hands the buttons
    /// pressed there to `on_button`.
    ///
    /// # Returns
    ///
    /// Always the controls. Without a session bus nothing shows them, which
    /// is logged; the player still plays.
    pub fn attach(
        _app: &AppHandle,
        runtime: &Handle,
        on_button: impl Fn(Button) + Send + Sync + 'static,
    ) -> Option<Self> {
        let (updates, queue) = mpsc::unbounded_channel();
        let _entered = runtime.enter();
        spawn_service(SERVICE, async move {
            match Server::new(BUS_NAME, Player::new(on_button)).await {
                Ok(server) => serve(&server, queue).await,
                Err(err) => tracing::info!(error = %err, "no system media controls"),
            }
        });
        Some(Self { updates })
    }

    /// Shows what is playing.
    pub fn describe(&mut self, playing: &NowPlaying) {
        self.queue(Update::Describe(playing.clone()));
    }

    /// Shows playing or paused, with the position.
    pub fn set_playback(&mut self, playback: Playback) {
        self.queue(Update::Playback(playback));
    }

    /// Queues `update`; dropped when there is no server to show it.
    fn queue(&self, update: Update) {
        let _ = self.updates.send(update);
    }
}

/// Applies updates until the controls are dropped.
async fn serve(server: &Server<Player>, mut updates: mpsc::UnboundedReceiver<Update>) {
    while let Some(update) = updates.recv().await {
        async {
            let changed = server.imp().apply(update);
            if let Err(err) = server.properties_changed([changed]).await {
                fail_pass();
                tracing::debug!(error = %err, "media controls refused an update");
            }
        }
        .instrument(pass_span(SERVICE))
        .await;
    }
}

/// What the controls show at the moment.
#[derive(Debug, Default)]
struct Shown {
    /// What is playing.
    playing: NowPlaying,
    /// Playing or paused, and where.
    playback: Playback,
}

impl Shown {
    /// The playback state as MPRIS names it.
    fn status(&self) -> PlaybackStatus {
        match self.playback {
            Playback::Stopped => PlaybackStatus::Stopped,
            Playback::Paused(_) => PlaybackStatus::Paused,
            Playback::Playing(_) => PlaybackStatus::Playing,
        }
    }

    /// The position; zero when nothing is loaded.
    fn position(&self) -> Time {
        match self.playback {
            Playback::Stopped => Time::ZERO,
            Playback::Paused(at) | Playback::Playing(at) => time(at),
        }
    }

    /// The metadata of what is playing.
    fn metadata(&self) -> Metadata {
        let mut metadata = Metadata::new();
        if self.playing.title.is_none() {
            metadata.set_trackid(Some(TrackId::NO_TRACK));
            return metadata;
        }
        metadata.set_trackid(track());
        metadata.set_title(self.playing.title.as_deref());
        metadata.set_artist(self.playing.artist.as_deref().map(|artist| [artist]));
        metadata.set_length(self.playing.duration.map(time));
        metadata
    }
}

/// The id of the loaded track.
fn track() -> Option<TrackId> {
    TrackId::try_from(TRACK).ok()
}

/// `duration` in MPRIS's microseconds, held at the largest it can carry.
fn time(duration: Duration) -> Time {
    Time::from_micros(i64::try_from(duration.as_micros()).unwrap_or(i64::MAX))
}

/// The player as MPRIS sees it.
struct Player {
    /// What the controls show.
    shown: Mutex<Shown>,
    /// Hears the buttons.
    on_button: Box<dyn Fn(Button) + Send + Sync>,
}

impl Player {
    /// A player with nothing loaded.
    fn new(on_button: impl Fn(Button) + Send + Sync + 'static) -> Self {
        Self {
            shown: Mutex::default(),
            on_button: Box::new(on_button),
        }
    }

    /// What the controls show, recovered from a panicked holder.
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `update` in.
    ///
    /// # Returns
    ///
    /// The property to announce.
    fn apply(&self, update: Update) -> Property {
        let mut shown = self.shown();
        match update {
            Update::Describe(playing) => {
                shown.playing = playing;
                Property::Metadata(shown.metadata())
            }
            Update::Playback(playback) => {
                shown.playback = playback;
                Property::PlaybackStatus(shown.status())
            }
        }
    }

    /// Hands `button` on.
    fn press(&self, button: Button) -> fdo::Result<()> {
        (self.on_button)(button);
        Ok(())
    }
}

/// The window itself.
impl RootInterface for Player {
    async fn raise(&self) -> fdo::Result<()> {
        self.press(Button::Raise)
    }

    async fn quit(&self) -> fdo::Result<()> {
        Ok(())
    }

    async fn can_quit(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_fullscreen(&self, _fullscreen: bool) -> zbus::Result<()> {
        Ok(())
    }

    async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn can_raise(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn has_track_list(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn identity(&self) -> fdo::Result<String> {
        Ok(DISPLAY_NAME.to_owned())
    }

    async fn desktop_entry(&self) -> fdo::Result<String> {
        Ok(String::new())
    }

    async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// What plays in it. The volume, repeat and shuffle are not offered here,
/// and asking to change them is refused; there is only one speed.
impl PlayerInterface for Player {
    async fn next(&self) -> fdo::Result<()> {
        self.press(Button::Next)
    }

    async fn previous(&self) -> fdo::Result<()> {
        self.press(Button::Previous)
    }

    async fn pause(&self) -> fdo::Result<()> {
        self.press(Button::Pause)
    }

    async fn play_pause(&self) -> fdo::Result<()> {
        self.press(Button::Toggle)
    }

    async fn stop(&self) -> fdo::Result<()> {
        self.press(Button::Stop)
    }

    async fn play(&self) -> fdo::Result<()> {
        self.press(Button::Play)
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        let (direction, by) = match media_controls::seek(offset.as_micros()) {
            Seek::Forward(by) => (Direction::Forward, by),
            Seek::Backward(by) => (Direction::Backward, by),
        };
        self.press(Button::SeekBy(direction, by))
    }

    async fn set_position(&self, track_id: TrackId, position: Time) -> fdo::Result<()> {
        let loaded = {
            let shown = self.shown();
            shown.playing.title.is_some().then_some(Loaded {
                length: shown.playing.duration,
            })
        };
        match media_controls::set_position(loaded, track_id.as_str(), position.as_micros()) {
            Some(at) => self.press(Button::SetPosition(at)),
            None => Ok(()),
        }
    }

    async fn open_uri(&self, _uri: String) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported(
            "books are opened in the window".into(),
        ))
    }

    async fn playback_status(&self) -> fdo::Result<PlaybackStatus> {
        Ok(self.shown().status())
    }

    async fn loop_status(&self) -> fdo::Result<LoopStatus> {
        Ok(LoopStatus::None)
    }

    async fn set_loop_status(&self, _loop_status: LoopStatus) -> zbus::Result<()> {
        Err(fdo::Error::NotSupported("books do not repeat".into()).into())
    }

    async fn rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(1.0)
    }

    async fn set_rate(&self, rate: PlaybackRate) -> zbus::Result<()> {
        // The specification has zero mean Pause. The minimum and maximum say
        // that 1.0 is the only rate, and any other may be ignored.
        if rate == 0.0 {
            self.press(Button::Pause)?;
        }
        Ok(())
    }

    async fn shuffle(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_shuffle(&self, _shuffle: bool) -> zbus::Result<()> {
        Err(fdo::Error::NotSupported("books play in order".into()).into())
    }

    async fn metadata(&self) -> fdo::Result<Metadata> {
        Ok(self.shown().metadata())
    }

    async fn volume(&self) -> fdo::Result<Volume> {
        Ok(1.0)
    }

    async fn set_volume(&self, _volume: Volume) -> zbus::Result<()> {
        Err(fdo::Error::NotSupported("the volume is set in the window".into()).into())
    }

    async fn position(&self) -> fdo::Result<Time> {
        Ok(self.shown().position())
    }

    async fn minimum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(1.0)
    }

    async fn maximum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(1.0)
    }

    async fn can_go_next(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn can_go_previous(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn can_play(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn can_pause(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn can_seek(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn can_control(&self) -> fdo::Result<bool> {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// A player and the buttons it heard.
    fn player() -> (Player, Arc<Mutex<Vec<Button>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hears = Arc::clone(&heard);
        let player = Player::new(move |button| hears.lock().unwrap().push(button));
        (player, heard)
    }

    /// A book of ten seconds.
    fn book() -> NowPlaying {
        NowPlaying {
            title: Some("The Book".into()),
            artist: Some("An Author".into()),
            duration: Some(Duration::from_secs(10)),
        }
    }

    #[tokio::test]
    async fn the_controls_show_the_last_update() {
        let (player, _) = player();
        assert_eq!(
            player.metadata().await.unwrap().trackid(),
            Some(TrackId::NO_TRACK)
        );
        player.apply(Update::Describe(book()));
        let changed = player.apply(Update::Playback(Playback::Playing(Duration::from_millis(
            1500,
        ))));
        assert!(matches!(
            changed,
            Property::PlaybackStatus(PlaybackStatus::Playing)
        ));
        let metadata = player.metadata().await.unwrap();
        assert_eq!(metadata.title(), Some("The Book"));
        assert_eq!(metadata.artist(), Some(vec!["An Author".to_owned()]));
        assert_eq!(metadata.length(), Some(Time::from_secs(10)));
        assert_eq!(metadata.trackid(), track());
        assert!(track().is_some());
        assert_eq!(player.position().await.unwrap(), Time::from_millis(1500));
        player.apply(Update::Describe(NowPlaying::default()));
        player.apply(Update::Playback(Playback::Stopped));
        assert_eq!(player.metadata().await.unwrap().title(), None);
        assert_eq!(player.position().await.unwrap(), Time::ZERO);
    }

    #[tokio::test]
    async fn buttons_and_seeks_reach_the_handler() {
        let (player, heard) = player();
        player.play_pause().await.unwrap();
        player.raise().await.unwrap();
        player.seek(Time::from_secs(-10)).await.unwrap();
        player.seek(Time::from_secs(30)).await.unwrap();
        assert_eq!(
            *heard.lock().unwrap(),
            [
                Button::Toggle,
                Button::Raise,
                Button::SeekBy(Direction::Backward, Duration::from_secs(10)),
                Button::SeekBy(Direction::Forward, Duration::from_secs(30)),
            ]
        );
    }

    #[tokio::test]
    async fn only_a_rate_of_zero_does_something() {
        let (player, heard) = player();
        for rate in [1.0, 2.0, -1.0, f64::NAN, 0.0] {
            player.set_rate(rate).await.unwrap();
        }
        assert_eq!(*heard.lock().unwrap(), [Button::Pause]);
    }

    #[tokio::test]
    async fn settings_the_app_does_not_take_are_refused() {
        let (player, heard) = player();
        for refused in [
            player.set_volume(0.0).await,
            player.set_shuffle(true).await,
            player.set_loop_status(LoopStatus::Track).await,
        ] {
            assert!(matches!(
                refused,
                Err(zbus::Error::FDO(err)) if matches!(*err, fdo::Error::NotSupported(_))
            ));
        }
        assert!(heard.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_position_outside_the_loaded_track_is_ignored() {
        let (player, heard) = player();
        let here = || track().unwrap();
        player
            .set_position(here(), Time::from_secs(1))
            .await
            .unwrap();
        player.apply(Update::Describe(book()));
        for (id, at) in [
            (TrackId::NO_TRACK, 1),
            (here(), -1),
            (here(), 11),
            (here(), 4),
        ] {
            player.set_position(id, Time::from_secs(at)).await.unwrap();
        }
        assert_eq!(
            *heard.lock().unwrap(),
            [Button::SetPosition(Duration::from_secs(4))]
        );
    }
}
