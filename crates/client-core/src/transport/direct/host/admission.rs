//! Direct admission, pairing and local consent.
use super::*;

impl<C: Client> Shared<C> {
    /// Whether [`Self::by_key`] would admit `hello` with what this host has
    /// cached, without asking the server: told to the controller, so that a
    /// device admitted by its key never needs a code or a confirmation.
    pub(super) fn admits(&self, hello: &DirectHello) -> bool {
        if let Some(user) = self.client.account_user_id() {
            let host_id = &self.local.identity.device_id;
            if self.records.own_device(&user, &hello.public_key).is_some()
                || self
                    .records
                    .friend_device(&user, host_id, &hello.public_key)
                    .is_some()
            {
                return true;
            }
        }
        self.records.find_trusted(&hello.public_key).is_some()
    }

    /// `direct.pair` (`docs/access-model.md` §7.4): exchange nonces, show
    /// the code, and once both users agreed trust each other with full
    /// control.
    pub(super) async fn pair<R, W>(
        &self,
        reader: &mut R,
        writer: &mut W,
        ekm: &[u8],
        hello: &DirectHello,
        request: &DirectPair,
    ) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let commit = farwing_protocol::crypto::unb64(&request.commit)
            .ok()
            .filter(|c| c.len() == 32)
            .ok_or_else(|| refuse(ErrorCode::BadRequest, "invalid pairing request"))?;
        {
            let mut limits = self.pairing.lock().unwrap_or_else(|e| e.into_inner());
            let now = std::time::Instant::now();
            limits
                .declined
                .retain(|_, at| now.duration_since(*at) < PAIRING_DECLINED);
            if limits.declined.contains_key(&hello.device_id) {
                return Err(refuse_with(
                    ErrorCode::RateLimited,
                    "pairing recently declined",
                    serde_json::json!({ "reason": refusal_reason::PAIRING_RECENTLY_DECLINED }),
                ));
            }
            if limits
                .last
                .is_some_and(|at| now.duration_since(at) < PAIRING_SPACING)
                || limits
                    .any_declined
                    .is_some_and(|at| now.duration_since(at) < PAIRING_AFTER_ANY_DECLINE)
            {
                return Err(refuse(
                    ErrorCode::RateLimited,
                    "pairing requests too frequent",
                ));
            }
            limits.last = Some(now);
        }
        let nonce: [u8; 32] = rand::random();
        write_frame(
            writer,
            &Envelope::new(
                dtypes::PAIR_NONCE,
                DirectPairNonce {
                    nonce: farwing_protocol::crypto::b64(&nonce),
                },
            ),
        )
        .await?;
        let message = self
            .read(reader, Duration::from_millis(wire::HANDSHAKE_TIMEOUT_MS))
            .await?;
        ensure!(message.kind == dtypes::PAIR_REVEAL, "对端没有按协议配对");
        let reveal: DirectPairNonce = message.body().context("配对消息格式无效")?;
        let theirs = farwing_protocol::crypto::unb64(&reveal.nonce)
            .ok()
            .filter(|n| n.len() == 32)
            .ok_or_else(|| refuse(ErrorCode::BadRequest, "invalid pairing message"))?;
        if farwing_protocol::crypto::pairing_commit(&theirs).as_slice() != commit.as_slice() {
            return Err(refuse(ErrorCode::BadRequest, "pairing verification failed"));
        }
        let code = farwing_protocol::crypto::pairing_code(ekm, &theirs, &nonce);
        let declined = |this: &Self| {
            let mut limits = this.pairing.lock().unwrap_or_else(|e| e.into_inner());
            let now = std::time::Instant::now();
            limits.declined.insert(hello.device_id.clone(), now);
            limits.any_declined = Some(now);
        };
        // This side's answer and the controller's agreement may come in
        // either order; one read of the connection serves until the latter.
        let asked = self.client.assistance().confirm_pairing(
            hello.name.clone(),
            hello.device_id.clone(),
            hello.public_key.clone(),
            code,
        );
        let mut asked = std::pin::pin!(asked);
        let mut controller = std::pin::pin!(read_frame(reader));
        let mut ours = false;
        let mut theirs_agreed = false;
        let waited = timeout(Duration::from_secs(70), async {
            while !(ours && theirs_agreed) {
                tokio::select! {
                    _ = self.cancel.cancelled() => bail!("被控端已停止直连"),
                    decision = &mut asked, if !ours => match decision {
                        Decision::Trust => ours = true,
                        // Why nobody answered (locked, busy, closed) stays
                        // here: an unknown peer learns only "no".
                        Decision::Unavailable(reason) => {
                            tracing::info!(reason, "pairing request not shown");
                            return Err(refuse(ErrorCode::AssistRejected, "pairing declined"));
                        }
                        Decision::Reject | Decision::Allow => {
                            declined(self);
                            return Err(refuse_with(
                                ErrorCode::AssistRejected,
                                "pairing declined",
                                serde_json::json!({ "reason": refusal_reason::PAIRING_DECLINED }),
                            ));
                        }
                    },
                    frame = &mut controller, if !theirs_agreed => match frame {
                        Ok(Some(envelope)) if envelope.kind == dtypes::PAIR_CONFIRM => {
                            theirs_agreed = true;
                        }
                        // Anything else, or a closed connection: it gave up.
                        _ => bail!("对端取消了配对"),
                    },
                }
            }
            Ok(())
        })
        .await;
        match waited {
            Ok(result) => result?,
            Err(_) => {
                declined(self);
                return Err(refuse(ErrorCode::Timeout, "pairing timed out"));
            }
        }
        // Each side trusts the other with full control; the controller
        // agreed, so it trusts this device too.
        self.client
            .assistance()
            .trust_paired(&hello.name, &hello.device_id, &hello.public_key);
        self.records.save_known_host(store::KnownHost {
            device_id: hello.device_id.clone(),
            public_key: hello.public_key.clone(),
            name: hello.name.clone(),
            address: String::new(),
            connect_id: String::new(),
            trusted: true,
            last_seen: 0,
        });
        write_frame(
            writer,
            &Envelope::new(
                dtypes::PAIRED,
                DirectPaired {
                    grants: farwing_protocol::caps::all(),
                    name: self.local.name.clone(),
                    platform: crate::product::platform(),
                    version: crate::product::version().to_owned(),
                },
            ),
        )
        .await?;
        tracing::info!(device = %hello.device_id, "paired with a controller");
        Ok(())
    }

    /// `direct.auth` (`docs/access-model.md` §2.2): one of the account's
    /// devices, a friend's device under the friend's grants, or a device
    /// this host trusts. The device ID was checked against the key.
    pub(super) async fn by_key(&self, hello: &DirectHello) -> Result<Authorized> {
        if let Some(user) = self.client.account_user_id() {
            let host_id = self.local.identity.device_id.clone();
            let mut own = self.records.own_device(&user, &hello.public_key);
            let mut friend = self
                .records
                .friend_device(&user, &host_id, &hello.public_key);
            // Devices leave the account and friends' grants change on the
            // server: ask it again when it is used (at most every few
            // seconds), so a removed device is not still taken as this
            // account's; the cache stands in while the server is out of reach.
            if (own.is_none() || !self.client.offline()) && self.refresh_account_cache().await {
                own = self.records.own_device(&user, &hello.public_key);
                friend = self
                    .records
                    .friend_device(&user, &host_id, &hello.public_key);
            }
            if own.is_some() {
                return Ok(Authorized {
                    relation: Relation::Own,
                    grants: farwing_protocol::caps::all(),
                    key: None,
                });
            }
            if let Some(friend) = friend {
                return Ok(Authorized {
                    relation: Relation::Friend,
                    grants: store::with_view(&friend.grants),
                    key: None,
                });
            }
        }
        if let Some(device) = self.records.find_trusted(&hello.public_key) {
            self.records.touch_trusted(&hello.public_key);
            return Ok(Authorized {
                relation: Relation::Trusted,
                grants: store::with_view(&device.grants),
                key: None,
            });
        }
        Err(refuse_with(
            ErrorCode::Forbidden,
            "device not trusted",
            serde_json::json!({ "reason": refusal_reason::NOT_TRUSTED }),
        ))
    }

    /// Fetch the account's devices and friend grants once in a while, for a
    /// device that is not cached yet.
    async fn refresh_account_cache(&self) -> bool {
        {
            let mut last = self.own_refreshed.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|at| at.elapsed() < Duration::from_secs(10)) {
                return false;
            }
            *last = Some(std::time::Instant::now());
        }
        match timeout(Duration::from_secs(5), self.client.refresh_account_cache()).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::debug!(error = %format!("{error:#}"), "account device cache not refreshed");
                false
            }
            Err(_) => false,
        }
    }

    /// Remote assistance with the assistance code or local confirmation.
    pub(super) async fn assist<R, W>(
        &self,
        reader: &mut R,
        writer: &mut W,
        ekm: &[u8],
        hello: &DirectHello,
        pake: &DirectPake,
    ) -> Result<Authorized>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let assistance = self.client.assistance();
        let settings = assistance.settings();
        // Without a code the controller asks this device's user, whatever
        // the access code settings: only the user here lets it in.
        if pake.messages.is_empty() {
            write_frame(
                writer,
                &Envelope::new(
                    dtypes::PAKE,
                    DirectPake {
                        kind: pake_kind::ASSIST.into(),
                        confirmation: true,
                        ..Default::default()
                    },
                ),
            )
            .await?;
            return self.confirmed(reader, hello, &settings, None).await;
        }
        if !settings.enabled || settings.validate().is_err() {
            return Err(refuse_with(
                ErrorCode::AssistUnavailable,
                "no access code",
                serde_json::json!({ "reason": refusal_reason::NO_ACCESS_CODE }),
            ));
        }
        if assistance.locked() {
            return Err(refuse_with(
                ErrorCode::RateLimited,
                "too many wrong access codes",
                serde_json::json!({ "reason": refusal_reason::CODE_LOCKED }),
            ));
        }
        let mut key = None;
        if settings.mode.needs_password() {
            let (messages, confirm, keys) = assistance.direct_pake(ekm, &pake.messages);
            write_frame(
                writer,
                &Envelope::new(
                    dtypes::PAKE,
                    DirectPake {
                        kind: pake_kind::ASSIST.into(),
                        messages,
                        confirm,
                        confirmation: settings.mode.needs_confirmation(),
                    },
                ),
            )
            .await?;
            let received = match self
                .read(reader, Duration::from_millis(wire::HANDSHAKE_TIMEOUT_MS))
                .await
            {
                Ok(message) if message.kind == dtypes::CONFIRM => {
                    message.body::<DirectConfirm>().ok().map(|c| c.confirm)
                }
                _ => None,
            };
            key = received.and_then(|confirm| {
                keys.into_iter().flatten().find(|key| {
                    farwing_protocol::crypto::direct_confirm_matches(
                        key,
                        ROLE_CONTROLLER,
                        ekm,
                        &confirm,
                    )
                })
            });
            if key.is_none() {
                assistance.record_failure();
                tracing::warn!(device = %hello.device_id, "direct assistance refused: wrong code");
                return Err(refuse(ErrorCode::AssistCodeInvalid, "wrong access code"));
            }
        } else {
            write_frame(
                writer,
                &Envelope::new(
                    dtypes::PAKE,
                    DirectPake {
                        kind: pake_kind::ASSIST.into(),
                        confirmation: true,
                        ..Default::default()
                    },
                ),
            )
            .await?;
        }
        if settings.mode.needs_confirmation() {
            return self.confirmed(reader, hello, &settings, key).await;
        }
        Ok(Authorized {
            relation: Relation::Assist,
            grants: settings.grants(),
            key,
        })
    }

    /// Asks this device's user to let the controller in.
    async fn confirmed<R>(
        &self,
        reader: &mut R,
        hello: &DirectHello,
        settings: &crate::features::host::assist::Settings,
        key: Option<[u8; 32]>,
    ) -> Result<Authorized>
    where
        R: AsyncRead + Unpin,
    {
        let asked = timeout(
            CONFIRMATION_TIMEOUT,
            self.client.assistance().confirm_direct(
                hello.name.clone(),
                hello.device_id.clone(),
                hello.public_key.clone(),
            ),
        );
        // Anything from the controller while it waits, or a closed
        // connection, means it gave up: the request ends here too.
        let decision = tokio::select! {
            _ = self.cancel.cancelled() => Decision::Reject,
            decision = asked => decision.unwrap_or(Decision::Reject),
            _ = read_frame(reader) => Decision::Reject,
        };
        match decision {
            Decision::Allow => Ok(Authorized {
                relation: Relation::Assist,
                grants: settings.grants(),
                key,
            }),
            // Trusted from now on: so is this session, and the
            // controller learns it needs no code next time.
            Decision::Trust => Ok(Authorized {
                relation: Relation::Trusted,
                grants: self.records.find_trusted(&hello.public_key).map_or_else(
                    || store::with_view(&settings.grants()),
                    |d| store::with_view(&d.grants),
                ),
                key,
            }),
            Decision::Unavailable(reason) => {
                tracing::info!(reason, "direct confirmation not shown");
                Err(refuse(ErrorCode::AssistRejected, "connection declined"))
            }
            Decision::Reject => Err(refuse(ErrorCode::AssistRejected, "connection declined")),
        }
    }
}
