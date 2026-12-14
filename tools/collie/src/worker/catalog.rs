//! Decide when a catalog read is needed and which consumers may use it.
use crate::polling::Interest;
use std::time::Duration;
use tokio::sync::watch;

pub(super) use crate::backend::catalog::Read;

/// A resume or an explicit refresh must not wait out the rest of a polling
/// interval. Stopping the window should not itself trigger any network I/O.
pub(super) async fn next(
    requests: &mut watch::Receiver<u64>,
    interest: &mut watch::Receiver<Interest>,
    delay: Duration,
) -> Option<Read> {
    let timer = tokio::time::sleep(delay);
    tokio::pin!(timer);
    loop {
        let state = *interest.borrow();
        tokio::select! {
            biased;
            request = requests.changed() => return request.ok().map(|()| Read::Workspace),
            changed = interest.changed() => {
                changed.ok()?;
                if interest.borrow_and_update().visible {
                    return Some(Read::Workspace);
                }
            }
            _ = &mut timer, if state.visible || state.alerts => {
                return Some(if state.visible { Read::Poll } else { Read::Alerts });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    const SOON: Duration = Duration::from_millis(30);
    const LATER: Duration = Duration::from_secs(60);
    const VISIBLE: Interest = Interest {
        visible: true,
        alerts: false,
    };
    const HIDDEN: Interest = Interest {
        visible: false,
        alerts: false,
    };
    const ALERTS: Interest = Interest {
        visible: false,
        alerts: true,
    };

    #[tokio::test]
    async fn foreground_timer_can_reuse_data_but_explicit_actions_cannot() {
        let (request, mut requests) = watch::channel(0);
        let (_lifecycle, mut interest) = watch::channel(VISIBLE);
        assert_eq!(
            next(&mut requests, &mut interest, Duration::ZERO).await,
            Some(Read::Poll)
        );
        request.send_replace(1);
        assert_eq!(
            next(&mut requests, &mut interest, Duration::ZERO).await,
            Some(Read::Workspace)
        );
    }

    #[tokio::test]
    async fn hidden_catalog_waits_for_resume_and_returns_immediately() {
        let (_request, mut requests) = watch::channel(0);
        let (lifecycle, mut interest) = watch::channel(VISIBLE);
        lifecycle.send_replace(HIDDEN);
        let read = next(&mut requests, &mut interest, Duration::ZERO);
        tokio::pin!(read);
        assert!(
            timeout(SOON, &mut read).await.is_err(),
            "passive workspace read after onStop"
        );
        lifecycle.send_replace(VISIBLE);
        assert_eq!(timeout(SOON, read).await.unwrap(), Some(Read::Workspace));
    }

    #[tokio::test]
    async fn background_alerts_do_not_request_workspace_layouts() {
        let (_request, mut requests) = watch::channel(0);
        let (lifecycle, mut interest) = watch::channel(ALERTS);
        assert_eq!(
            next(&mut requests, &mut interest, Duration::ZERO).await,
            Some(Read::Alerts)
        );
        lifecycle.send_replace(VISIBLE);
        assert_eq!(
            timeout(SOON, next(&mut requests, &mut interest, LATER))
                .await
                .unwrap(),
            Some(Read::Workspace)
        );
    }

    #[tokio::test]
    async fn disabling_background_alerts_stops_reads_without_losing_resume() {
        let (_request, mut requests) = watch::channel(0);
        let (lifecycle, mut interest) = watch::channel(ALERTS);
        lifecycle.send_replace(HIDDEN);
        let read = next(&mut requests, &mut interest, Duration::ZERO);
        tokio::pin!(read);
        assert!(timeout(SOON, &mut read).await.is_err());
        lifecycle.send_replace(ALERTS);
        assert_eq!(timeout(SOON, read).await.unwrap(), Some(Read::Alerts));
    }

    #[tokio::test]
    async fn explicit_refresh_wins_over_a_background_alert_timer() {
        let (request, mut requests) = watch::channel(0);
        let (_lifecycle, mut interest) = watch::channel(ALERTS);
        request.send_replace(1);
        request.send_replace(2);
        assert_eq!(
            next(&mut requests, &mut interest, Duration::ZERO).await,
            Some(Read::Workspace)
        );
        assert_eq!(*requests.borrow(), 2);
        assert_eq!(
            next(&mut requests, &mut interest, Duration::ZERO).await,
            Some(Read::Alerts)
        );
    }

    #[tokio::test]
    async fn hidden_catalog_still_honors_refresh_and_shutdown() {
        let (request, mut requests) = watch::channel(0);
        let (_lifecycle, mut interest) = watch::channel(HIDDEN);
        request.send_replace(1);
        assert_eq!(
            timeout(SOON, next(&mut requests, &mut interest, LATER))
                .await
                .unwrap(),
            Some(Read::Workspace)
        );
        drop(request);
        assert_eq!(
            timeout(SOON, next(&mut requests, &mut interest, LATER))
                .await
                .unwrap(),
            None
        );
    }
}
