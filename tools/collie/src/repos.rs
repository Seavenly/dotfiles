use std::sync::mpsc;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::hq::{Client, decode};

#[derive(Deserialize)]
pub struct Listing {
    pub paths: Vec<String>,
    pub home: Option<String>,
    pub scanning: bool,
    pub warning: Option<String>,
}

pub struct Worker {
    request: mpsc::Sender<bool>,
    listing: mpsc::Receiver<Result<Listing, String>>,
}

impl Worker {
    pub(crate) fn start(client: Client, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let (request, reads) = mpsc::channel();
        let (send, listing) = mpsc::channel();
        std::thread::Builder::new()
            .name("repo-picker-client".into())
            .spawn(move || {
                while let Ok(mut refresh) = reads.recv() {
                    for next in reads.try_iter() {
                        refresh |= next;
                    }
                    let path = if refresh {
                        "/v1/repos?refresh=1"
                    } else {
                        "/v1/repos"
                    };
                    let response = client
                        .agent
                        .get(format!("{}{path}", client.origin))
                        .header("Authorization", &client.authorization)
                        .config()
                        .http_status_as_error(false)
                        .build()
                        .call()
                        .context("Could not read the Rex host's project directories")
                        .and_then(|response| decode(response, 2 * 1024 * 1024));
                    if send
                        .send(response.map_err(|error| error.to_string()))
                        .is_err()
                    {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Self { request, listing })
    }

    pub fn request(&self, refresh: bool) -> Result<()> {
        self.request
            .send(refresh)
            .context("Repository reader stopped")
    }

    pub fn drain(&self) -> impl Iterator<Item = Result<Listing, String>> + '_ {
        self.listing.try_iter()
    }
}
