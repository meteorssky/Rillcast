// @ts-check
(function () {
  const sendIpc = (payload) => {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(payload));
    }
  };

  const AUTHOR_PALETTE = ["#c084fc", "#60a5fa", "#34d399", "#fbbf24", "#f472b6", "#38bdf8", "#fb7185"];
  const authorColor = (name) => {
    let hash = 0;
    for (let i = 0; i < name.length; i += 1) {
      hash = (hash * 31 + name.charCodeAt(i)) >>> 0;
    }
    return AUTHOR_PALETTE[hash % AUTHOR_PALETTE.length];
  };

  const layoutEl = document.getElementById("app-layout");
  const channelList = document.getElementById("channel-list");
  const activeAvatar = document.getElementById("active-avatar");
  const channelRailList = document.getElementById("channel-rail-list");
  const activeTitle = document.getElementById("active-title");
  const activePlatformBadge = document.getElementById("active-platform-badge");
  const activeLiveBadge = document.getElementById("active-live-badge");
  const activeViewersBadge = document.getElementById("active-viewers-badge");
  const activeStreamTitle = document.getElementById("active-stream-title");
  const emptyState = document.getElementById("empty-state");
  const offlineBanner = document.getElementById("offline-banner");
  const offlineText = document.getElementById("offline-text");
  const manualRaidBtn = document.getElementById("manual-raid-btn");
  const diagOverlay = document.getElementById("diag-overlay");
  const diagGrid = document.getElementById("diag-grid");
  const toggleDiagBtn = document.getElementById("toggle-diag");
  const chatLog = document.getElementById("chat-log");
  const chatStatus = document.getElementById("chat-status");
  const chatStatusText = document.getElementById("chat-status-text");
  const chatResumeBtn = document.getElementById("chat-resume-btn");
  const settingsDialog = document.getElementById("settings-dialog");
  const vodDialog = document.getElementById("vod-dialog");
  const vodChannelInput = document.getElementById("vod-channel-input");
  const vodStatus = document.getElementById("vod-status");
  const vodList = document.getElementById("vod-list");
  const twitchAuthStatus = document.getElementById("twitch-auth-status");
  const youtubeAuthStatus = document.getElementById("youtube-auth-status");
  const streamlinkImportStatus = document.getElementById("streamlink-import-status");
  const notificationsToggle = document.getElementById("notifications-toggle");
  const toastContainer = document.getElementById("toast-container");
  const settingsPathStatus = document.getElementById("settings-path-status");
  const configStatus = document.getElementById("config-status");
  const updateStatus = document.getElementById("update-status");
  const qualitySelect = document.getElementById("quality-select");
  const playerEl = document.getElementById("player");

  const prefDefaultQuality = document.getElementById("pref-default-quality");
  const prefDefaultVolume = document.getElementById("pref-default-volume");
  const prefVolumeLabel = document.getElementById("pref-volume-label");
  const prefStartMuted = document.getElementById("pref-start-muted");
  const prefLowLatency = document.getElementById("pref-low-latency");
  const prefDropGuard = document.getElementById("pref-drop-guard");
  const dropGuardStatus = document.getElementById("drop-guard-status");
  const envInfoEl = document.getElementById("env-info");
  const envAdviceEl = document.getElementById("env-advice");
  const envRedetectBtn = document.getElementById("env-redetect-btn");
  const prefCodecPolicy = document.getElementById("pref-codec-policy");
  const prefAdStrategy = document.getElementById("pref-ad-strategy");
  const prefWindowsToast = document.getElementById("pref-windows-toast");
  const prefInAppToast = document.getElementById("pref-in-app-toast");
  const prefPollInterval = document.getElementById("pref-poll-interval");
  const prefShowSidebar = document.getElementById("pref-show-sidebar");
  const prefShowChat = document.getElementById("pref-show-chat");
  const prefShowDiag = document.getElementById("pref-show-diag");
  const prefChatFontSize = document.getElementById("pref-chat-font-size");
  const prefChatFontLabel = document.getElementById("pref-chat-font-label");
  const prefChatMaxMessages = document.getElementById("pref-chat-max-messages");
  const prefAutoClaimPoints = document.getElementById("pref-auto-claim-points");
  const channelPointsBar = document.getElementById("channel-points-bar");
  const pointsBalanceEl = document.getElementById("points-balance");
  const pointsStreakEl = document.getElementById("points-streak");
  const claimPointsBtn = document.getElementById("claim-points-btn");

  let activeHls = null;
  /** Variants reported by the resolver for the loaded stream (for manual quality switching). */
  let activeVariants = [];
  let chatAutoScroll = true;
  let chatMaxMessages = 300;
  let playerLowLatency = true;
  let savedChannelsCache = [];
  let notifyChannelsCache = [];
  let activeChannelTab = "live";
  let lastChannelsSnap = null;
  /** Profile of the offline channel last reported by the backend (Twitch only). */
  let lastProfile = null;
  const offlineProfileEl = document.getElementById("offline-profile");
  const offlineProfileBanner = document.getElementById("offline-profile-banner");
  const offlineProfileAvatar = document.getElementById("offline-profile-avatar");
  const offlineProfileName = document.getElementById("offline-profile-name");
  const offlineProfileRole = document.getElementById("offline-profile-role");
  const offlineProfileDesc = document.getElementById("offline-profile-desc");
  const offlineProfileStats = document.getElementById("offline-profile-stats");
  const formatProfileDate = (iso) => {
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString();
  };
  const tabLiveChannels = document.getElementById("tab-live-channels");
  const tabOfflineChannels = document.getElementById("tab-offline-channels");
  const liveCountBadge = document.getElementById("live-count-badge");
  const offlineCountBadge = document.getElementById("offline-count-badge");
  const prefDefaultLiveChannel = document.getElementById("pref-default-live-channel");
  function setChannelTab(tab) {
    activeChannelTab = tab === "offline" ? "offline" : "live";
    tabLiveChannels?.classList.toggle("active", activeChannelTab === "live");
    tabLiveChannels?.setAttribute("aria-selected", activeChannelTab === "live" ? "true" : "false");
    tabOfflineChannels?.classList.toggle("active", activeChannelTab === "offline");
    tabOfflineChannels?.setAttribute("aria-selected", activeChannelTab === "offline" ? "true" : "false");
    if (lastChannelsSnap) {
      window.__RILLCAST_UI__.applySnapshot(lastChannelsSnap);
    }
  }
  tabLiveChannels?.addEventListener("click", () => setChannelTab("live"));
  tabOfflineChannels?.addEventListener("click", () => setChannelTab("offline"));
  function channelKey(ch) {
    const id = ch.platform === "twitch" ? String(ch.id || "").toLowerCase() : String(ch.id || "");
    return `${ch.platform}:${id}`;
  }
  let appliedInitialPrefs = false;
  let activeTwitchChannel = "";

  const formatDuration = (secs) => {
    const h = Math.floor(secs / 3600);
    const m = Math.floor((secs % 3600) / 60);
    const s = secs % 60;
    return [h, m, s].map((v) => String(v).padStart(2, "0")).join(":");
  };

  document.getElementById("open-vods").addEventListener("click", () => {
    if (!vodChannelInput.value.trim() && activeTwitchChannel) {
      vodChannelInput.value = activeTwitchChannel;
    }
    vodDialog.showModal();
    if (vodChannelInput.value.trim()) {
      vodStatus.textContent = "讀取中...";
      sendIpc({ cmd: "fetch_vods", channel: vodChannelInput.value.trim() });
    }
  });
  document.getElementById("fetch-vods-btn").addEventListener("click", () => {
    const ch = vodChannelInput.value.trim();
    if (!ch) return;
    vodStatus.textContent = "讀取中...";
    vodList.innerHTML = "";
    sendIpc({ cmd: "fetch_vods", channel: ch });
  });

  const setPanelState = (cls, _btn, storageKey, hidden) => {
    layoutEl.classList.toggle(cls, hidden);
    try { localStorage.setItem(storageKey, hidden ? "1" : "0"); } catch {}
  };
  try {
    if (localStorage.getItem("rillcast.hideSidebar") === "1") {
      setPanelState("hide-sidebar", null, "rillcast.hideSidebar", true);
    }
    if (localStorage.getItem("rillcast.hideChat") === "1") {
      setPanelState("hide-chat", null, "rillcast.hideChat", true);
    }
  } catch {}
  const toggleSidebar = () => setPanelState("hide-sidebar", null, "rillcast.hideSidebar", !layoutEl.classList.contains("hide-sidebar"));
  const toggleChat = () => setPanelState("hide-chat", null, "rillcast.hideChat", !layoutEl.classList.contains("hide-chat"));
  document.getElementById("collapse-sidebar").addEventListener("click", toggleSidebar);
  document.getElementById("expand-sidebar").addEventListener("click", toggleSidebar);
  document.getElementById("collapse-chat").addEventListener("click", toggleChat);
  document.getElementById("expand-chat").addEventListener("click", toggleChat);
  document.getElementById("refresh-followed-btn").addEventListener("click", () => {
    sendIpc({ cmd: "refresh_followed" });
  });
  window.addEventListener("keydown", (e) => {
    if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "b") {
      e.preventDefault();
      toggleSidebar();
    } else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "c") {
      e.preventDefault();
      toggleChat();
    }
  });

  document.getElementById("add-channel-form").addEventListener("submit", (e) => {
    e.preventDefault();
    const platform = document.getElementById("platform-select").value;
    const input = document.getElementById("channel-input");
    const id = input.value.trim();
    if (!id) return;
    sendIpc({ cmd: "add_channel", platform, id });
    input.value = "";
  });

  // Maps a resolver variant to an hls.js level: exact bandwidth first, then height (+fps).
  const findLevelIndex = (hls, variant) => {
    const levels = hls.levels || [];
    let idx = levels.findIndex((l) => variant.bandwidth && l.bitrate === variant.bandwidth);
    if (idx >= 0) return idx;
    const sameHeight = levels
      .map((l, i) => ({ l, i }))
      .filter(({ l }) => variant.height && l.height === variant.height);
    if (sameHeight.length === 0) return -1;
    const fps = variant.fps;
    const withFps = sameHeight.find(
      ({ l }) => fps && l.attrs && Math.round(Number(l.attrs["FRAME-RATE"])) === fps
    );
    return (withFps || sameHeight[0]).i;
  };

  /** Quality the user picked (or the saved default); null means automatic (hls.js ABR). */
  let preferredQuality = null;

  // The user's choice wins over automatic selection. If the stored choice is not offered by
  // the current stream (e.g. another channel lacks it), fall back to automatic for this
  // stream only and keep the stored preference for later streams.
  function applyPreferredQuality(hls) {
    const variant = preferredQuality ? activeVariants.find((v) => v.id === preferredQuality) : null;
    const idx = variant ? findLevelIndex(hls, variant) : -1;
    if (idx >= 0) {
      hls.currentLevel = idx;
      qualitySelect.value = preferredQuality;
    } else {
      hls.currentLevel = -1;
      qualitySelect.value = "";
    }
  }

  qualitySelect.addEventListener("change", (e) => {
    const val = e.target.value;
    preferredQuality = val ? val : null;
    sendIpc({ cmd: "set_quality", id: preferredQuality });
    if (activeHls) applyPreferredQuality(activeHls);
  });

  toggleDiagBtn.addEventListener("click", () => {
    const hidden = diagOverlay.classList.toggle("hidden");
    toggleDiagBtn.classList.toggle("active", !hidden);
  });

  manualRaidBtn.addEventListener("click", () => {
    sendIpc({ cmd: "accept_manual_raid" });
  });

  const activateSettingsTab = (target) => {
    document.querySelectorAll(".settings-tab").forEach((t) => {
      t.classList.toggle("active", t.getAttribute("data-tab") === target);
    });
    document.querySelectorAll(".settings-panel").forEach((p) => {
      p.classList.toggle("active", p.getAttribute("data-panel") === target);
    });
  };

  document.getElementById("open-accounts").addEventListener("click", () => {
    activateSettingsTab("accounts");
    settingsDialog.showModal();
  });
  document.getElementById("open-settings").addEventListener("click", () => {
    settingsDialog.showModal();
  });
  document.getElementById("login-twitch-btn").addEventListener("click", () => {
    sendIpc({ cmd: "login_platform", platform: "twitch" });
  });
  document.getElementById("cancel-twitch-login-btn").addEventListener("click", () => {
    sendIpc({ cmd: "cancel_twitch_login" });
  });
  document.getElementById("reopen-twitch-login-btn").addEventListener("click", () => {
    sendIpc({ cmd: "reopen_twitch_login" });
  });
  document.getElementById("logout-twitch-btn").addEventListener("click", () => {
    sendIpc({ cmd: "logout_platform", platform: "twitch" });
  });
  document.getElementById("login-youtube-btn").addEventListener("click", () => {
    sendIpc({ cmd: "login_platform", platform: "youtube" });
  });
  document.getElementById("logout-youtube-btn").addEventListener("click", () => {
    sendIpc({ cmd: "logout_platform", platform: "youtube" });
  });
  document.getElementById("detect-streamlink-btn").addEventListener("click", () => {
    sendIpc({ cmd: "import_streamlink_config", content: null });
  });
  document.getElementById("apply-streamlink-btn").addEventListener("click", () => {
    const input = document.getElementById("streamlink-config-input");
    if (input.value.trim()) {
      sendIpc({ cmd: "import_streamlink_config", content: input.value });
    }
  });
  notificationsToggle.addEventListener("change", () => {
    sendIpc({ cmd: "set_notifications_enabled", enabled: notificationsToggle.checked });
  });

  document.querySelectorAll(".settings-tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      activateSettingsTab(tab.getAttribute("data-tab"));
    });
  });

  prefDefaultVolume.addEventListener("input", () => {
    prefVolumeLabel.textContent = `${prefDefaultVolume.value}%`;
  });
  prefChatFontSize.addEventListener("input", () => {
    prefChatFontLabel.textContent = `${prefChatFontSize.value} px`;
  });

  let pendingPointsClaim = null;
  let lastClaimErrorNotice = "";
  claimPointsBtn.addEventListener("click", () => {
    if (!pendingPointsClaim) return;
    lastClaimErrorNotice = "";
    claimPointsBtn.disabled = true;
    claimPointsBtn.textContent = "領取中...";
    sendIpc({
      cmd: "claim_channel_points",
      channel_id: pendingPointsClaim.channel_id,
      claim_id: pendingPointsClaim.claim_id,
    });
  });

  document.getElementById("save-prefs-btn").addEventListener("click", () => {
    const preferences = {
      default_quality: prefDefaultQuality.value || null,
      low_latency_mode: prefLowLatency.checked,
      drop_guard: prefDropGuard.value || "auto",
      default_volume: Number(prefDefaultVolume.value) || 0,
      start_muted: prefStartMuted.checked,
      codec_policy: prefCodecPolicy.value || "auto",
      ad_boundary_strategy: prefAdStrategy.value || "keep_playing",
      notifications_enabled: notificationsToggle.checked,
      windows_toast_enabled: prefWindowsToast.checked,
      in_app_toast_enabled: prefInAppToast.checked,
      poll_interval_secs: Number(prefPollInterval.value) || 60,
      show_sidebar_by_default: prefShowSidebar.checked,
      show_chat_by_default: prefShowChat.checked,
      chat_font_size: Number(prefChatFontSize.value) || 13,
      chat_max_messages: Number(prefChatMaxMessages.value) || 300,
      show_diag_hud_by_default: prefShowDiag.checked,
      auto_claim_channel_points: prefAutoClaimPoints.checked,
      saved_channels: savedChannelsCache,
      notify_channels: notifyChannelsCache,
      default_live_channel: (prefDefaultLiveChannel?.value || "").trim() || null,
    };
    sendIpc({ cmd: "update_preferences", preferences });
    playerEl.volume = Math.min(1, Math.max(0, preferences.default_volume / 100));
    playerEl.muted = preferences.start_muted;
    settingsDialog.close();
  });

  document.getElementById("reset-prefs-btn").addEventListener("click", () => {
    sendIpc({ cmd: "reset_preferences" });
  });
  document.getElementById("save-token-btn").addEventListener("click", () => {
    const input = document.getElementById("twitch-token-input");
    if (input.value) {
      sendIpc({ cmd: "save_twitch_token", token: input.value });
      input.value = "";
    }
  });
  document.getElementById("twitch-token-input").addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    // Enter would otherwise submit the dialog form and close the settings.
    e.preventDefault();
    document.getElementById("save-token-btn").click();
  });
  document.getElementById("clear-token-btn").addEventListener("click", () => {
    sendIpc({ cmd: "clear_twitch_token" });
  });
  document.getElementById("rollback-btn").addEventListener("click", () => {
    sendIpc({ cmd: "rollback_update" });
  });

  chatLog.addEventListener("scroll", () => {
    const nearBottom = chatLog.scrollHeight - chatLog.scrollTop - chatLog.clientHeight < 24;
    chatAutoScroll = nearBottom;
    chatResumeBtn.classList.toggle("hidden", nearBottom);
  });
  chatResumeBtn.addEventListener("click", () => {
    chatAutoScroll = true;
    chatLog.scrollTop = chatLog.scrollHeight;
    chatResumeBtn.classList.add("hidden");
  });

  window.__RILLCAST_UI__ = {
    applySnapshot(snap) {
      lastChannelsSnap = snap;
      preferredQuality = snap.preferred_quality || null;
      if (snap.environment) {
        env.remote = !!snap.environment.remote_session;
        env.adapters = Array.isArray(snap.environment.adapters) ? snap.environment.adapters : [];
      }
      channelList.innerHTML = "";
      let activeChannelObj = null;
      const notifySet = new Set(
        Array.isArray(snap.preferences?.notify_channels) ? snap.preferences.notify_channels : []
      );
      const defaultLiveKey = snap.preferences?.default_live_channel || null;
      const allChannels = snap.channels || [];
      const liveChannels = allChannels.filter((ch) => ch.status === "live");
      const offlineChannels = allChannels.filter((ch) => ch.status !== "live");
      if (liveCountBadge) liveCountBadge.textContent = String(liveChannels.length);
      if (offlineCountBadge) offlineCountBadge.textContent = String(offlineChannels.length);

      for (const ch of allChannels) {
        if (
          snap.active_channel &&
          snap.active_channel.platform === ch.channel.platform &&
          snap.active_channel.id === ch.channel.id
        ) {
          activeChannelObj = ch;
          break;
        }
      }

      const renderAvatarContent = (container, avatarUrl, displayName) => {
        container.innerHTML = "";
        const initial = (displayName || "?")[0].toUpperCase();
        if (typeof avatarUrl === "string" && /^https?:\/\//i.test(avatarUrl)) {
          const img = document.createElement("img");
          img.src = avatarUrl;
          img.alt = displayName || "";
          img.loading = "lazy";
          img.referrerPolicy = "no-referrer";
          img.addEventListener("error", () => {
            container.textContent = initial;
          });
          container.appendChild(img);
        } else {
          container.textContent = initial;
        }
      };

      // Offline view: show the streamer's profile instead of a player. Falls back to the
      // channel list data when no richer profile (e.g. YouTube, fetch failure) is available.
      const renderOfflineProfile = (ch) => {
        if (!offlineProfileEl) return;
        const profile =
          lastProfile && ch.channel.platform === "twitch" && lastProfile.login === ch.channel.id
            ? lastProfile
            : null;
        const name = profile?.display_name || ch.display_name;
        renderAvatarContent(offlineProfileAvatar, profile?.avatar_url || ch.avatar_url, name);
        offlineProfileName.textContent = name;
        offlineProfileRole.className =
          "platform-badge twitch" + (profile?.role ? "" : " hidden");
        offlineProfileRole.textContent =
          profile?.role === "partner" ? "合作夥伴" : profile?.role === "affiliate" ? "聯盟夥伴" : "";

        offlineProfileBanner.innerHTML = "";
        const bannerUrl = profile?.banner_url;
        if (typeof bannerUrl === "string" && /^https:\/\//i.test(bannerUrl)) {
          const img = document.createElement("img");
          img.src = bannerUrl;
          img.alt = "";
          img.referrerPolicy = "no-referrer";
          img.addEventListener("error", () => offlineProfileBanner.classList.add("hidden"));
          offlineProfileBanner.appendChild(img);
          offlineProfileBanner.classList.remove("hidden");
        } else {
          offlineProfileBanner.classList.add("hidden");
        }

        offlineProfileDesc.textContent = profile?.description || "";
        offlineProfileDesc.classList.toggle("hidden", !profile?.description);

        offlineProfileStats.innerHTML = "";
        const addStat = (label, value) => {
          if (!value) return;
          const dt = document.createElement("dt");
          dt.textContent = label;
          const dd = document.createElement("dd");
          dd.textContent = value;
          offlineProfileStats.append(dt, dd);
        };
        if (typeof profile?.follower_count === "number") {
          addStat("追隨者", profile.follower_count.toLocaleString());
        }
        addStat("上次直播", profile?.last_broadcast_title || ch.title || "");
        addStat("上次開播時間", profile?.last_broadcast_at ? formatProfileDate(profile.last_broadcast_at) : "");
        addStat("頻道建立", profile?.created_at ? formatProfileDate(profile.created_at) : "");
        offlineProfileEl.classList.remove("hidden");
      };

      const isActiveChannel = (ch) =>
        !!snap.active_channel &&
        snap.active_channel.platform === ch.channel.platform &&
        snap.active_channel.id === ch.channel.id;

      // The collapsed sidebar always lists the live channels, whichever tab is selected.
      channelRailList.replaceChildren(
        ...liveChannels.map((ch) => {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "rail-channel" + (isActiveChannel(ch) ? " active" : "");
          const viewers =
            typeof ch.viewer_count === "number" ? `${ch.viewer_count.toLocaleString()} 人觀看` : "";
          btn.title = [ch.display_name, ch.title, viewers].filter(Boolean).join("\n");
          btn.setAttribute("aria-label", ch.display_name);
          const avatar = document.createElement("span");
          avatar.className = "channel-avatar";
          renderAvatarContent(avatar, ch.avatar_url, ch.display_name);
          btn.appendChild(avatar);
          btn.addEventListener("click", () => {
            sendIpc({ cmd: "select_channel", platform: ch.channel.platform, id: ch.channel.id });
          });
          const li = document.createElement("li");
          li.appendChild(btn);
          return li;
        }),
      );

      const appendChannelItem = (ch) => {
        const isActive = isActiveChannel(ch);

        const key = channelKey(ch.channel);
        // A known official Twitch setting decides; the local bell is only a fallback.
        const officialState = snap.official_notify ? snap.official_notify[key] : undefined;
        const isOfficial = typeof officialState === "boolean";
        const notifyOn = isOfficial ? officialState : notifySet.has(key);
        const isDefault = defaultLiveKey === key;

        const li = document.createElement("li");
        li.className = "channel-item" + (isActive ? " active" : "");

        const left = document.createElement("div");
        left.className = "channel-left";

        const dot = document.createElement("span");
        dot.className = "dot" + (ch.status === "live" ? " live" : "");

        const avatarEl = document.createElement("span");
        avatarEl.className = "channel-avatar";
        renderAvatarContent(avatarEl, ch.avatar_url, ch.display_name);

        const pill = document.createElement("span");
        pill.className = `platform-pill ${ch.channel.platform}`;
        pill.textContent = ch.channel.platform === "twitch" ? "TW" : "YT";

        const textWrap = document.createElement("div");
        textWrap.className = "channel-text";
        const nameEl = document.createElement("div");
        nameEl.className = "channel-name";
        nameEl.textContent = ch.display_name;
        const subEl = document.createElement("div");
        subEl.className = "channel-sub";
        const viewerText =
          ch.status === "live" && typeof ch.viewer_count === "number"
            ? `👁 ${ch.viewer_count.toLocaleString()}｜`
            : "";
        subEl.textContent =
          viewerText +
          (ch.title || (ch.status === "live" ? "直播中" : ch.status === "offline" ? "離線" : "待連線"));
        textWrap.append(nameEl, subEl);

        left.append(dot, avatarEl, pill, textWrap);

        const actions = document.createElement("div");
        actions.className = "channel-actions";

        const notifyBtn = document.createElement("button");
        notifyBtn.type = "button";
        notifyBtn.className = "channel-action-btn notify-btn" + (notifyOn ? " is-on" : "");
        notifyBtn.textContent = notifyOn ? "🔔" : "🔕";
        notifyBtn.title = isOfficial
          ? notifyOn
            ? "開台通知：開（依 Twitch 官方通知設定，請到 Twitch 修改）"
            : "開台通知：關（依 Twitch 官方通知設定，請到 Twitch 修改）"
          : notifyOn
            ? "已開啟開台通知（點擊關閉）"
            : "未開啟開台通知（點擊開啟）";
        notifyBtn.setAttribute("aria-pressed", notifyOn ? "true" : "false");
        if (isOfficial) {
          notifyBtn.classList.add("is-official");
          notifyBtn.disabled = true;
        }
        notifyBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          if (isOfficial) return;
          sendIpc({ cmd: "toggle_channel_notify", platform: ch.channel.platform, id: ch.channel.id });
        });

        const defaultBtn = document.createElement("button");
        defaultBtn.type = "button";
        defaultBtn.className = "channel-action-btn default-btn" + (isDefault ? " is-on" : "");
        defaultBtn.textContent = isDefault ? "★" : "☆";
        defaultBtn.title = isDefault ? "目前為預設開播主播（點擊取消）" : "設為預設開播主播（開播自動切換）";
        defaultBtn.setAttribute("aria-pressed", isDefault ? "true" : "false");
        defaultBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          sendIpc({
            cmd: "toggle_default_live_channel",
            platform: ch.channel.platform,
            id: ch.channel.id,
          });
        });

        const removeBtn = document.createElement("button");
        removeBtn.type = "button";
        removeBtn.className = "channel-remove";
        removeBtn.textContent = "✕";
        removeBtn.title = "移除頻道";
        removeBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          sendIpc({ cmd: "remove_channel", platform: ch.channel.platform, id: ch.channel.id });
        });

        actions.append(notifyBtn, defaultBtn, removeBtn);
        li.append(left, actions);
        li.addEventListener("click", () => {
          sendIpc({ cmd: "select_channel", platform: ch.channel.platform, id: ch.channel.id });
        });
        channelList.appendChild(li);
      };

      const visibleChannels = activeChannelTab === "offline" ? offlineChannels : liveChannels;
      if (visibleChannels.length === 0) {
        const empty = document.createElement("li");
        empty.className = "channel-empty-hint";
        empty.textContent =
          activeChannelTab === "offline" ? "目前無未開播頻道" : "目前無開播中頻道";
        channelList.appendChild(empty);
      } else {
        visibleChannels.forEach(appendChannelItem);
      }

      // A VOD owns the player area: nothing about the (live) active channel may cover it.
      const vodActive =
        snap.playback_kind === "vod" &&
        (snap.playback_phase === "resolving" || snap.playback_phase === "playing");

      if (activeChannelObj) {
        if (activeChannelObj.channel.platform === "twitch") {
          activeTwitchChannel = activeChannelObj.channel.id;
        }
        emptyState.classList.add("hidden");
        activeAvatar.classList.remove("hidden");
        renderAvatarContent(activeAvatar, activeChannelObj.avatar_url, activeChannelObj.display_name);
        activeTitle.textContent = activeChannelObj.display_name;
        activePlatformBadge.className = `platform-badge ${activeChannelObj.channel.platform}`;
        activePlatformBadge.textContent = activeChannelObj.channel.platform.toUpperCase();
        activeLiveBadge.classList.toggle("hidden", activeChannelObj.status !== "live");
        if (activeViewersBadge) {
          if (activeChannelObj.status === "live" && typeof activeChannelObj.viewer_count === "number") {
            activeViewersBadge.classList.remove("hidden");
            activeViewersBadge.textContent = `👁 ${activeChannelObj.viewer_count.toLocaleString()} 人觀看`;
          } else {
            activeViewersBadge.classList.add("hidden");
          }
        }
        activeStreamTitle.textContent = activeChannelObj.title || `${activeChannelObj.channel.platform} 頻道`;

        if (activeChannelObj.status === "offline" && !vodActive) {
          offlineBanner.classList.remove("hidden");
          offlineText.textContent = `${activeChannelObj.display_name} 目前離線`;
          renderOfflineProfile(activeChannelObj);
        } else {
          offlineBanner.classList.add("hidden");
          offlineProfileEl?.classList.add("hidden");
        }
      } else {
        emptyState.classList.toggle("hidden", vodActive);
        offlineProfileEl?.classList.add("hidden");
        activeAvatar.classList.add("hidden");
        activeTitle.textContent = "尚未選擇頻道";
        activePlatformBadge.classList.add("hidden");
        activeLiveBadge.classList.add("hidden");
        activeViewersBadge?.classList.add("hidden");
        activeStreamTitle.textContent = "從左側加入或選擇頻道開始觀看";
        offlineBanner.classList.add("hidden");
      }

      if (snap.pending_raid && !vodActive) {
        offlineBanner.classList.remove("hidden");
        manualRaidBtn.classList.remove("hidden");
        manualRaidBtn.textContent = `手動前往 Raid 目標：${snap.pending_raid.display_name}`;
      } else {
        manualRaidBtn.classList.add("hidden");
      }

      let twitchBadge = "未登入";
      if (snap.twitch_account_logged_in) {
        twitchBadge = snap.twitch_account_name ? `已登入為 ${snap.twitch_account_name}` : "已登入";
      } else if (snap.twitch_web_logged_in) {
        twitchBadge = "已登入（網頁權杖）";
      }
      twitchAuthStatus.textContent = twitchBadge;
      document.getElementById("twitch-account-status").textContent = snap.twitch_account_status || "";
      const deviceLogin = snap.twitch_device_login;
      document.getElementById("twitch-device-login").classList.toggle("hidden", !deviceLogin);
      document.getElementById("twitch-user-code").textContent = deviceLogin?.user_code || "";
      document.getElementById("twitch-verification-uri").textContent =
        deviceLogin?.verification_uri || "";
      document.getElementById("twitch-login-status").textContent = snap.twitch_login_status || "";
      twitchAuthStatus.className = "auth-badge" + (snap.twitch_logged_in ? " logged-in" : "");
      document.getElementById("login-twitch-btn")?.classList.toggle("hidden", !!snap.twitch_account_logged_in);
      document.getElementById("logout-twitch-btn")?.classList.toggle("hidden", !snap.twitch_logged_in);
      youtubeAuthStatus.textContent = snap.youtube_logged_in ? "已登入" : "未登入";
      youtubeAuthStatus.className = "auth-badge" + (snap.youtube_logged_in ? " logged-in" : "");
      document.getElementById("login-youtube-btn")?.classList.toggle("hidden", !!snap.youtube_logged_in);
      document.getElementById("logout-youtube-btn")?.classList.toggle("hidden", !snap.youtube_logged_in);
      if (typeof snap.notifications_enabled === "boolean") {
        notificationsToggle.checked = snap.notifications_enabled;
      }
      if (snap.preferences) {
        const p = snap.preferences;
        savedChannelsCache = Array.isArray(p.saved_channels) ? p.saved_channels : [];
        notifyChannelsCache = Array.isArray(p.notify_channels) ? p.notify_channels : [];
        if (prefDefaultLiveChannel) {
          prefDefaultLiveChannel.value = p.default_live_channel || "";
        }
        prefDefaultQuality.value = p.default_quality || "";
        prefDefaultVolume.value = String(p.default_volume ?? 100);
        prefVolumeLabel.textContent = `${prefDefaultVolume.value}%`;
        prefStartMuted.checked = !!p.start_muted;
        prefLowLatency.checked = p.low_latency_mode !== false;
        dropGuardPref = ["auto", "on", "off"].includes(p.drop_guard) ? p.drop_guard : "auto";
        prefDropGuard.value = dropGuardPref;
        prefCodecPolicy.value = p.codec_policy || "auto";
        codecPolicyPref = ["auto", "allow_hevc", "force_avc"].includes(p.codec_policy)
          ? p.codec_policy
          : "auto";
        prefAdStrategy.value = p.ad_boundary_strategy || "keep_playing";
        prefWindowsToast.checked = p.windows_toast_enabled !== false;
        prefInAppToast.checked = p.in_app_toast_enabled !== false;
        prefPollInterval.value = String(p.poll_interval_secs ?? 60);
        prefShowSidebar.checked = p.show_sidebar_by_default !== false;
        prefShowChat.checked = p.show_chat_by_default !== false;
        prefShowDiag.checked = !!p.show_diag_hud_by_default;
        prefChatFontSize.value = String(p.chat_font_size ?? 13);
        prefChatFontLabel.textContent = `${prefChatFontSize.value} px`;
        prefChatMaxMessages.value = String(p.chat_max_messages ?? 300);
        prefAutoClaimPoints.checked = p.auto_claim_channel_points !== false;

        chatMaxMessages = Number(p.chat_max_messages) || 300;
        playerLowLatency = p.low_latency_mode !== false;
        document.documentElement.style.setProperty("--chat-font-size", `${p.chat_font_size || 13}px`);

        if (!appliedInitialPrefs) {
          appliedInitialPrefs = true;
          playerEl.volume = Math.min(1, Math.max(0, (p.default_volume ?? 100) / 100));
          playerEl.muted = !!p.start_muted;
          if (!localStorage.getItem("rillcast.hideSidebar")) {
            setPanelState("hide-sidebar", null, "rillcast.hideSidebar", p.show_sidebar_by_default === false);
          }
          if (!localStorage.getItem("rillcast.hideChat")) {
            setPanelState("hide-chat", null, "rillcast.hideChat", p.show_chat_by_default === false);
          }
          if (p.show_diag_hud_by_default) {
            diagOverlay.classList.remove("hidden");
            toggleDiagBtn.classList.add("active");
          }
        }
      }
      if (settingsPathStatus) {
        settingsPathStatus.textContent = snap.settings_path ? `設定檔位置：${snap.settings_path}` : "";
      }
      streamlinkImportStatus.textContent = snap.streamlink_import_status || "";
      configStatus.textContent = `遠端設定：${snap.remote_config_source}｜解碼策略：${snap.codec_preference}`;
      if (snap.update_status) {
        updateStatus.textContent = `版本：${snap.update_status.current_version}`;
      }
    },

    appendChatEvent(ev) {
      if (ev.type === "connected") {
        chatStatus.className = "chat-status online";
        chatStatusText.textContent = "已連線";
        return;
      }
      if (ev.type === "disconnected") {
        chatStatus.className = "chat-status reconnecting";
        chatStatusText.textContent = "重連中";
        return;
      }
      if (ev.type !== "message") return;

      const line = document.createElement("div");
      line.className = "chat-line" + (ev.is_system ? " system" : "");
      const author = document.createElement("span");
      author.className = "chat-author";
      author.style.color = ev.is_system ? "#94a3b8" : authorColor(ev.author || "");
      author.textContent = ev.author + ":";
      line.appendChild(author);

      for (const frag of ev.fragments || []) {
        if (frag.kind === "text") {
          line.appendChild(document.createTextNode(frag.text));
        } else if (frag.kind === "emote" && frag.url) {
          const img = document.createElement("img");
          img.className = "chat-emote";
          img.src = frag.url;
          img.alt = frag.name;
          line.appendChild(img);
        } else if (frag.kind === "emote") {
          line.appendChild(document.createTextNode(frag.name));
        }
      }
      chatLog.appendChild(line);
      while (chatLog.children.length > chatMaxMessages) {
        chatLog.removeChild(chatLog.firstChild);
      }
      if (chatAutoScroll) {
        chatLog.scrollTop = chatLog.scrollHeight;
      }
    },

    updateDiagnostics(diag) {
      diagGrid.innerHTML = "";
      for (const [key, val] of Object.entries(diag || {})) {
        const kEl = document.createElement("span");
        kEl.className = "diag-k";
        kEl.textContent = key;
        const vEl = document.createElement("span");
        vEl.className = "diag-v";
        vEl.textContent = val === null || val === undefined ? "—" : String(val);
        diagGrid.append(kEl, vEl);
      }
    },

    pushLiveNotification(notif) {
      if (!notif || !notif.channel) return;
      const card = document.createElement("div");
      card.className = "toast-card";

      const head = document.createElement("div");
      head.className = "toast-head";
      const label = document.createElement("span");
      label.textContent = `🔴 ${notif.display_name || notif.channel.id} 開台了！`;
      const closeBtn = document.createElement("button");
      closeBtn.type = "button";
      closeBtn.className = "icon-btn";
      closeBtn.textContent = "✕";
      closeBtn.addEventListener("click", () => card.remove());
      head.append(label, closeBtn);

      const sub = document.createElement("div");
      sub.className = "toast-title";
      sub.textContent = notif.title || `${notif.channel.platform.toUpperCase()} 直播中`;

      const actions = document.createElement("div");
      actions.className = "toast-actions";
      const watchBtn = document.createElement("button");
      watchBtn.type = "button";
      watchBtn.className = "primary-btn";
      watchBtn.textContent = "立即觀看";
      watchBtn.addEventListener("click", () => {
        sendIpc({ cmd: "add_channel", platform: notif.channel.platform, id: notif.channel.id });
        sendIpc({ cmd: "select_channel", platform: notif.channel.platform, id: notif.channel.id });
        card.remove();
      });
      actions.appendChild(watchBtn);

      card.append(head, sub, actions);
      toastContainer.appendChild(card);
      setTimeout(() => {
        if (card.isConnected) card.remove();
      }, 10000);
    },

    applyVods(data) {
      vodList.innerHTML = "";
      if (data.error) {
        vodStatus.textContent = `讀取失敗：${data.error}`;
        return;
      }
      const vods = data.vods || [];
      vodStatus.textContent = vods.length
        ? `${data.channel}：找到 ${vods.length} 部 VOD`
        : `${data.channel}：沒有可顯示的 VOD`;
      for (const vod of vods) {
        const item = document.createElement("div");
        item.className = "vod-item";
        item.dataset.vodId = vod.id;

        const top = document.createElement("div");
        top.className = "vod-item-top";

        const info = document.createElement("div");
        const titleEl = document.createElement("div");
        titleEl.className = "vod-item-title";
        titleEl.textContent = vod.title;
        const metaEl = document.createElement("div");
        metaEl.className = "vod-item-meta";
        const dateStr = (vod.created_at || "").slice(0, 10);
        metaEl.textContent = `時長 ${formatDuration(vod.length_seconds || 0)}｜${dateStr}｜觀看 ${vod.view_count || 0}｜ID ${vod.id}`;
        info.append(titleEl, metaEl);

        const actions = document.createElement("div");
        actions.className = "vod-item-actions";
        const playBtn = document.createElement("button");
        playBtn.type = "button";
        playBtn.className = "vod-play-btn";
        playBtn.textContent = "播放";
        playBtn.addEventListener("click", () => {
          sendIpc({ cmd: "play_vod", vod_id: vod.id, title: vod.title });
          vodDialog.close();
        });

        const dlBtn = document.createElement("button");
        dlBtn.type = "button";
        dlBtn.className = "vod-download-btn";
        dlBtn.textContent = "下載";
        dlBtn.addEventListener("click", () => {
          if (dlBtn.dataset.downloading === "1") {
            sendIpc({ cmd: "cancel_vod_download", vod_id: vod.id });
            dlBtn.disabled = true;
            dlBtn.textContent = "取消中...";
          } else {
            dlBtn.dataset.downloading = "1";
            dlBtn.textContent = "取消下載";
            dlBtn.className = "danger-btn";
            sendIpc({ cmd: "download_vod", vod_id: vod.id, title: vod.title });
          }
        });
        actions.append(playBtn, dlBtn);
        top.append(info, actions);

        const dlStatus = document.createElement("div");
        dlStatus.className = "vod-dl-status hidden";
        item.append(top, dlStatus);
        vodList.appendChild(item);
      }
    },

    updateVodDownload(progress) {
      const item = vodList.querySelector(`[data-vod-id="${progress.vod_id}"]`);
      if (!item) return;
      const dlStatus = item.querySelector(".vod-dl-status");
      const dlBtn = item.querySelector(".vod-item-actions button:last-child");
      if (!dlStatus) return;
      dlStatus.classList.remove("hidden");
      if (progress.status === "downloading") {
        const mb = ((progress.bytes_written || 0) / (1024 * 1024)).toFixed(1);
        dlStatus.textContent = `下載中：${progress.completed_segments} / ${progress.total_segments} 分段（${mb} MB）`;
      } else if (progress.status === "completed") {
        dlStatus.textContent = `下載完成：${progress.output_path || ""}`;
        if (dlBtn) {
          dlBtn.disabled = false;
          dlBtn.dataset.downloading = "0";
          dlBtn.className = "vod-download-btn";
          dlBtn.textContent = "重新下載";
        }
      } else if (progress.status === "error") {
        dlStatus.textContent = `下載失敗：${progress.error || "未知錯誤"}`;
        if (dlBtn) {
          dlBtn.disabled = false;
          dlBtn.dataset.downloading = "0";
          dlBtn.className = "vod-download-btn";
          dlBtn.textContent = "重試下載";
        }
      }
    },

    updateChannelPoints(data) {
      if (!data || !data.status) {
        channelPointsBar.classList.add("hidden");
        pointsStreakEl?.classList.add("hidden");
        pendingPointsClaim = null;
        return;
      }
      const st = data.status;
      channelPointsBar.classList.remove("hidden");
      pointsBalanceEl.textContent = `🪙 ${Number(st.balance || 0).toLocaleString()}`;
      if (pointsStreakEl) {
        if (typeof st.watch_streak === "number" && st.watch_streak > 0) {
          pointsStreakEl.classList.remove("hidden");
          pointsStreakEl.textContent = `🔥 連看 ${st.watch_streak} 場`;
        } else {
          pointsStreakEl.classList.add("hidden");
        }
      }
      if (st.available_claim_id) {
        pendingPointsClaim = { channel_id: st.channel_id, claim_id: st.available_claim_id };
        claimPointsBtn.classList.remove("hidden");
        claimPointsBtn.disabled = false;
        if (st.claim_error) {
          claimPointsBtn.classList.add("is-blocked");
          claimPointsBtn.textContent = "需網頁領取";
          claimPointsBtn.title = st.claim_error;
          if (st.claim_error !== lastClaimErrorNotice) {
            lastClaimErrorNotice = st.claim_error;
            window.__RILLCAST_UI__.appendChatEvent({
              type: "message",
              author: "Rillcast",
              is_system: true,
              fragments: [{
                type: "text",
                text: `⚠️ 無法領取頻道點數寶箱：${st.claim_error}`,
              }],
            });
          }
        } else {
          lastClaimErrorNotice = "";
          claimPointsBtn.classList.remove("is-blocked");
          claimPointsBtn.textContent = "領取寶箱";
          claimPointsBtn.title = "領取頻道點數寶箱";
        }
      } else {
        pendingPointsClaim = null;
        claimPointsBtn.classList.add("hidden");
      }
      if (data.claimed_amount) {
        window.__RILLCAST_UI__.appendChatEvent({
          type: "message",
          author: "Rillcast",
          is_system: true,
          fragments: [{
            kind: "text",
            text: `已領取頻道點數獎勵 +${data.claimed_amount}（目前餘額：${Number(st.balance || 0).toLocaleString()}）`,
          }],
        });
      }
    },

    loadStream(url, variants, options) {
      isVod = !!options?.vod;
      hasPlayed = false;
      const startPosition = Number(options?.start_position) || 0;
      qualitySelect.innerHTML = '<option value="">自動畫質</option>';
      activeVariants = Array.isArray(variants) ? variants : [];
      for (const v of variants || []) {
        const opt = document.createElement("option");
        opt.value = v.id;
        opt.textContent = v.label || v.id;
        qualitySelect.appendChild(opt);
      }
      if (activeHls) {
        activeHls.destroy();
        activeHls = null;
      }
      isStreamLoaded = true;
      lastFragCc = null;
      codecPolicyNote = "";
      latencyNote = "";
      decodeCapKey = "";
      lastVideoTime = 0;
      lastProgressAt = Date.now();
      if (window.Hls && window.Hls.isSupported()) {
        // useMediaCapabilities=false: hls.js otherwise skips any level whose MediaCapabilities
        // result has smooth=false (observed for 1080p60 here), pinning automatic mode at 480p
        // even with a 275 Mbps bandwidth estimate. Automatic mode should follow network speed.
        const hls = new window.Hls({
          enableWorker: true,
          lowLatencyMode: playerLowLatency,
          useMediaCapabilities: false,
          // Frame-drop guard: lets hls.js cap the automatic level when playback keeps dropping
          // frames. Whether it is useful depends on the environment (see resolveDropGuard).
          capLevelOnFPSDrop: resolveDropGuard().enabled,
          // hls.js never changes the playback rate to catch up with the live edge unless this is
          // above 1; a small speed-up lets playback drift back to the target latency smoothly.
          maxLiveSyncPlaybackRate: playerLowLatency ? 1.1 : 1,
          // Set when a VOD is reloaded after a stall.
          ...(startPosition > 0 ? { startPosition } : {}),
        });
        activeHls = hls;
        // Twitch playlists advertise EXT-X-TARGETDURATION well above the real segment length
        // and carry no HOLD-BACK, so hls.js falls back to 3 x targetduration behind the live
        // edge. With low-latency mode on, target about 3 real segments instead (4-10 s).
        let latencyTuned = false;
        let catchUpUntil = 0;
        hls.on(window.Hls.Events.LEVEL_LOADED, (_ev, data) => {
          const d = data && data.details;
          if (latencyTuned || !d || !d.live) return;
          latencyTuned = true;
          const avg = d.averagetargetduration || d.targetduration || 0;
          if (!playerLowLatency || !avg) {
            latencyNote = "預設（3 × 宣告區段時長）";
            return;
          }
          const target = Math.min(10, Math.max(4, 3 * avg));
          hls.targetLatency = target;
          latencyNote = `低延遲（目標 ${target.toFixed(1)}s）`;
          // The start position was chosen before this tuning, so playback begins far behind the
          // new target and hls.js only speeds up when already close to it. Allow one jump to the
          // target during the first seconds of the stream.
          catchUpUntil = Date.now() + 30000;
        });
        hls.on(window.Hls.Events.MANIFEST_PARSED, () => {
          applyCodecPolicy(hls);
          refreshQualityOptions(hls);
          applyPreferredQuality(hls);
          playerEl.play().catch(() => {});
        });
        hls.on(window.Hls.Events.ERROR, (_ev, data) => {
          if (!data || !data.fatal) return;
          if (data.type === window.Hls.ErrorTypes.MEDIA_ERROR) {
            hls.recoverMediaError();
          }
          reportPlaybackAnomaly(`fatal HLS error: ${data.details || data.type || "unknown"}`);
        });
        hls.on(window.Hls.Events.FRAG_CHANGED, (_ev, data) => {
          lastFragCc = data.frag ? data.frag.cc : null;
          if (catchUpUntil) {
            if (Date.now() >= catchUpUntil) {
              catchUpUntil = 0;
            } else if (jumpToLiveTarget(hls)) {
              catchUpUntil = 0;
              latencyNote += "，已對齊目標";
            }
          }
          window.__RILLCAST_UI__.updateDiagnostics(collectPlaybackStats());
        });
        hls.on(window.Hls.Events.LEVEL_SWITCHED, () => {
          window.__RILLCAST_UI__.updateDiagnostics(collectPlaybackStats());
        });
        hls.loadSource(url);
        hls.attachMedia(playerEl);
      } else {
        playerEl.src = url;
        if (startPosition > 0) {
          playerEl.addEventListener(
            "loadedmetadata",
            () => { playerEl.currentTime = startPosition; },
            { once: true }
          );
        }
        playerEl.play().catch(() => {});
      }
    },

    /** Applies the offline channel profile pushed by the backend and re-renders the offline view. */
    applyChannelProfile(profile) {
      lastProfile = profile && typeof profile === "object" ? profile : null;
      if (lastChannelsSnap) window.__RILLCAST_UI__.applySnapshot(lastChannelsSnap);
    },

    /** Tears the player down, e.g. when the playback target changes. */
    stopPlayer() {
      isStreamLoaded = false;
      if (activeHls) {
        activeHls.destroy();
        activeHls = null;
      }
      playerEl.pause();
      playerEl.removeAttribute("src");
      playerEl.load();
    },

    /** Stops playback and marks chat disconnected when the channel went offline or was removed. */
    stopPlayback(chatText) {
      window.__RILLCAST_UI__.stopPlayer();
      chatStatus.className = "chat-status";
      chatStatusText.textContent = chatText || "已斷線（頻道離線）";
    },

    shutdown() {
      isStreamLoaded = false;
      if (activeHls) {
        activeHls.destroy();
        activeHls = null;
      }
      playerEl.pause();
      playerEl.removeAttribute("src");
      playerEl.load();
    },
  };

  window.addEventListener("beforeunload", () => {
    window.__RILLCAST_UI__.shutdown();
  });

  let isStreamLoaded = false;
  let isVod = false;
  let hasPlayed = false;
  let lastVideoTime = 0;
  let lastProgressAt = Date.now();
  let lastWatchdogReportAt = 0;
  function reportPlaybackAnomaly(reason) {
    if (!isStreamLoaded) return;
    // A VOD the user paused, or one at (or within a few seconds of) its end, is not broken.
    if (isVod) {
      if (hasPlayed && (playerEl.paused || playerEl.ended)) return;
      if (playerEl.duration - playerEl.currentTime < 5) return;
    }
    const now = Date.now();
    if (now - lastWatchdogReportAt < 20000) return;
    lastWatchdogReportAt = now;
    lastProgressAt = now;
    sendIpc({ cmd: "playback_anomaly", reason, position: playerEl.currentTime });
  }
  playerEl.addEventListener("error", () => {
    reportPlaybackAnomaly("video element error");
  });
  playerEl.addEventListener("playing", () => {
    hasPlayed = true;
  });
  setInterval(() => {
    if (!isStreamLoaded || playerEl.paused || playerEl.ended) {
      lastProgressAt = Date.now();
      return;
    }
    // Any movement counts, so that seeking backwards in a VOD is not reported as a stall.
    if (Math.abs(playerEl.currentTime - lastVideoTime) > 0.05) {
      lastVideoTime = playerEl.currentTime;
      lastProgressAt = Date.now();
    } else if (Date.now() - lastProgressAt >= 15000) {
      reportPlaybackAnomaly("playback stalled for 15s");
    }
  }, 5000);

  // ---- Environment detection and automatic playback profile ----
  /** Facts about this machine; `remote`/`adapters` come from the backend, the rest is measured here. */
  const env = {
    remote: false,
    adapters: [],
    renderer: "",
    dpr: 1,
    screen: "",
    refreshHz: null,
    /** codecs[family][resolutionClass] = { supported, smooth, power } from MediaCapabilities. */
    codecs: null,
    detected: false,
  };
  /** User override for the frame-drop guard: "auto" | "on" | "off". */
  let dropGuardPref = "auto";
  /** User override for the codec policy: "auto" | "allow_hevc" | "force_avc". */
  let codecPolicyPref = "auto";
  let codecPolicyNote = "";
  /** Which live-latency setting is in effect for the current stream (shown in the HUD). */
  let latencyNote = "";

  // Rules (kept explicit so the settings page can explain them):
  //  - a manual choice always wins;
  //  - on a remote desktop session or a display refreshing at <= 35 Hz, dropped frames come from
  //    how frames are presented, not from decoding, so lowering quality would not help -> off;
  //  - otherwise dropped frames do indicate a struggling decoder/renderer -> on.
  function resolveDropGuard() {
    if (dropGuardPref === "on") return { enabled: true, text: "開（手動）" };
    if (dropGuardPref === "off") return { enabled: false, text: "關（手動）" };
    if (env.remote) return { enabled: false, text: "關（自動：遠端桌面）" };
    if (env.refreshHz !== null && env.refreshHz <= 35) {
      return { enabled: false, text: `關（自動：顯示刷新率僅 ${env.refreshHz} Hz）` };
    }
    return { enabled: true, text: "開（自動）" };
  }

  function measureRefreshRate(durationMs = 1000) {
    return new Promise((resolve) => {
      if (document.hidden) {
        resolve(null);
        return;
      }
      let frames = 0;
      let start = 0;
      const tick = (t) => {
        if (!start) start = t;
        frames += 1;
        if (t - start >= durationMs) {
          resolve(Math.round(((frames - 1) * 1000) / (t - start)));
        } else {
          requestAnimationFrame(tick);
        }
      };
      requestAnimationFrame(tick);
      setTimeout(() => resolve(null), durationMs + 1500);
    });
  }

  function detectWebGlRenderer() {
    try {
      const canvas = document.createElement("canvas");
      const gl = canvas.getContext("webgl") || canvas.getContext("experimental-webgl");
      if (!gl) return "";
      const ext = gl.getExtension("WEBGL_debug_renderer_info");
      return String(gl.getParameter(ext ? ext.UNMASKED_RENDERER_WEBGL : gl.RENDERER) || "");
    } catch (_e) {
      return "";
    }
  }

  // Codecs and resolution classes probed through MediaCapabilities, i.e. what this player
  // (WebView2) can decode, which is what matters for playback. Level strings are high enough
  // for the largest class. `power` (powerEfficient) is Chromium's hint for hardware decoding.
  const CODEC_PROBES = [
    { family: "avc", label: "AVC / H.264", type: "avc1.640034" },
    { family: "hevc", label: "HEVC / H.265", type: "hvc1.1.6.L153.B0" },
    { family: "vp9", label: "VP9", type: "vp09.00.51.08" },
    { family: "av1", label: "AV1", type: "av01.0.13M.08" },
  ];
  const RES_CLASSES = [
    { key: "1080", label: "1080p60", width: 1920, height: 1080, bitrate: 8000000 },
    { key: "1440", label: "1440p60", width: 2560, height: 1440, bitrate: 16000000 },
    { key: "2160", label: "2160p60", width: 3840, height: 2160, bitrate: 30000000 },
  ];

  async function probeCodec(type, res) {
    try {
      const r = await navigator.mediaCapabilities.decodingInfo({
        type: "media-source",
        video: {
          contentType: `video/mp4; codecs="${type}"`,
          width: res.width,
          height: res.height,
          bitrate: res.bitrate,
          framerate: 60,
        },
      });
      return { supported: r.supported, smooth: r.smooth, power: r.powerEfficient };
    } catch (_e) {
      return null;
    }
  }

  async function detectCodecs() {
    const out = {};
    for (const codec of CODEC_PROBES) {
      out[codec.family] = {};
      for (const res of RES_CLASSES) {
        out[codec.family][res.key] = await probeCodec(codec.type, res);
      }
    }
    env.codecs = out;
  }

  const codecFamily = (codec) => {
    const c = String(codec || "").toLowerCase();
    if (c.startsWith("avc")) return "avc";
    if (c.startsWith("hvc1") || c.startsWith("hev1")) return "hevc";
    if (c.startsWith("av01")) return "av1";
    if (c.startsWith("vp09") || c.startsWith("vp9")) return "vp9";
    return "other";
  };
  const resClass = (height) => (height <= 1080 ? "1080" : height <= 1440 ? "1440" : "2160");

  // Codec policy, applied to the levels of each stream before automatic selection starts:
  //  - "allow_hevc": keep every level the browser can play;
  //  - "force_avc": keep AVC only;
  //  - "auto": keep AVC, and keep other codecs only where hardware decoding was detected.
  // Never removes every level, and does not guess for codecs that were not probed yet.
  function applyCodecPolicy(hls) {
    codecPolicyNote = "";
    if (codecPolicyPref === "allow_hevc") {
      codecPolicyNote = "允許所有編碼";
      return;
    }
    const levels = hls.levels || [];
    const keep = levels.map((l) => {
      const fam = codecFamily(l.videoCodec);
      if (fam === "avc" || fam === "other") return true;
      if (codecPolicyPref === "force_avc") return false;
      const r = env.codecs && env.codecs[fam] ? env.codecs[fam][resClass(l.height || 1080)] : undefined;
      if (r === undefined) return true;
      return !!(r && r.supported && r.power);
    });
    const removed = keep.filter((k) => !k).length;
    if (removed === 0 || !keep.some(Boolean)) {
      codecPolicyNote = codecPolicyPref === "force_avc" ? "僅 AVC" : "自動（無需排除）";
      return;
    }
    for (let i = levels.length - 1; i >= 0; i -= 1) {
      if (!keep[i]) hls.removeLevel(i);
    }
    codecPolicyNote =
      codecPolicyPref === "force_avc"
        ? `僅 AVC（排除 ${removed} 個層級）`
        : `自動（排除 ${removed} 個非硬體解碼層級）`;
  }

  // Seeks to the target live position, but only when that position is already buffered so the
  // jump cannot stall, and only when playback is clearly behind (more than 6 s over target).
  function jumpToLiveTarget(hls) {
    const target = hls.targetLatency;
    const pos = hls.liveSyncPosition;
    const latency = hls.latency;
    if (typeof target !== "number" || typeof pos !== "number" || !(latency > target + 6)) {
      return false;
    }
    const buffered = playerEl.buffered;
    for (let i = 0; i < buffered.length; i += 1) {
      if (pos >= buffered.start(i) && pos <= buffered.end(i)) {
        playerEl.currentTime = pos;
        return true;
      }
    }
    return false;
  }

  // Hide quality choices whose level was removed by the codec policy.
  function refreshQualityOptions(hls) {
    for (const opt of Array.from(qualitySelect.options)) {
      if (!opt.value) continue;
      const variant = activeVariants.find((v) => v.id === opt.value);
      if (variant && findLevelIndex(hls, variant) < 0) opt.remove();
    }
  }

  const describeCodec = (r) =>
    !r
      ? "未知"
      : !r.supported
        ? "不支援"
        : `${r.power ? "硬體" : "軟體"}${r.smooth ? "" : "（不順暢）"}`;

  function renderEnvInfo() {
    if (!envInfoEl) return;
    envInfoEl.innerHTML = "";
    const add = (label, value) => {
      const dt = document.createElement("dt");
      dt.textContent = label;
      const dd = document.createElement("dd");
      dd.textContent = value;
      envInfoEl.append(dt, dd);
    };
    add("工作階段", env.remote ? "遠端桌面（RDP）" : "本機");
    const adapters = env.adapters
      .map((a) => `${a.name}${a.attached ? "（接螢幕）" : ""}${a.primary ? "（主要）" : ""}`)
      .join("；");
    add("系統顯示卡", adapters || "未知");
    add("播放器使用的 GPU", env.renderer || "未知");
    add("螢幕", env.screen ? `${env.screen}（縮放 ${env.dpr}x）` : "未知");
    add(
      "實測刷新率",
      env.refreshHz === null
        ? env.detected
          ? "無法量測（視窗被隱藏？）"
          : "量測中…"
        : `${env.refreshHz} Hz`
    );
    for (const codec of CODEC_PROBES) {
      add(
        codec.label,
        env.codecs
          ? RES_CLASSES.map((res) => `${res.label} ${describeCodec(env.codecs[codec.family][res.key])}`).join("｜")
          : "偵測中…"
      );
    }
    add("掉幀保護", resolveDropGuard().text);
    if (dropGuardStatus) {
      dropGuardStatus.textContent = "變更後，下次載入串流時生效。";
    }
    const advice = [];
    if (env.remote) {
      advice.push(
        "偵測到遠端桌面：畫面以遠端傳輸的速率呈現，掉幀不代表解碼能力不足；60 fps 影片也無法完整呈現。"
      );
    } else if (env.refreshHz !== null && env.refreshHz <= 35) {
      advice.push(`顯示刷新率只有 ${env.refreshHz} Hz，60 fps 影片只會呈現約一半的影格。`);
    }
    const realAdapters = env.adapters.filter((a) => !/remote display|basic render/i.test(a.name));
    if (!env.remote && realAdapters.length > 1) {
      advice.push(
        "系統有多張顯示卡。若要指定播放用的 GPU，請到 Windows「設定 > 系統 > 顯示器 > 圖形」，把 msedgewebview2.exe 設為高效能。"
      );
    }
    if (envAdviceEl) envAdviceEl.textContent = advice.join(" ");
  }

  async function detectEnvironment() {
    env.dpr = window.devicePixelRatio || 1;
    env.screen = `${Math.round(screen.width * env.dpr)}x${Math.round(screen.height * env.dpr)}`;
    env.renderer = detectWebGlRenderer();
    env.refreshHz = null;
    env.codecs = null;
    env.detected = false;
    renderEnvInfo();
    await detectCodecs();
    renderEnvInfo();
    env.refreshHz = await measureRefreshRate();
    env.detected = true;
    renderEnvInfo();
    sendIpc({
      cmd: "log_environment",
      summary: [
        `gpu=${env.renderer || "?"}`,
        `screen=${env.screen}`,
        `dpr=${env.dpr}`,
        `refresh=${env.refreshHz === null ? "?" : `${env.refreshHz}Hz`}`,
        ...CODEC_PROBES.map(
          (codec) =>
            `${codec.family}=` +
            RES_CLASSES.map((res) => `${res.key}:${describeCodec(env.codecs[codec.family][res.key])}`).join("/")
        ),
        `codec_policy=${codecPolicyPref}`,
        `drop_guard=${resolveDropGuard().text}`,
      ].join(" "),
    });
  }

  envRedetectBtn?.addEventListener("click", () => {
    detectEnvironment();
  });
  // Codec support is probed right away so the first stream already honors the policy;
  // the full detection (refresh-rate measurement, log line) follows shortly after.
  detectCodecs().then(renderEnvInfo);
  setTimeout(() => detectEnvironment(), 2000);

  // ---- Playback stats ("stats for nerds") shown in the diagnostics HUD ----
  let lastFragCc = null;
  let decodeCapKey = "";
  let decodeCapLabel = "—";
  const fmtMbps = (bps) =>
    typeof bps === "number" && Number.isFinite(bps) && bps > 0 ? `${(bps / 1e6).toFixed(2)} Mbps` : "—";
  const levelLabel = (l) => {
    if (!l) return "—";
    const fps = l.attrs && l.attrs["FRAME-RATE"] ? Math.round(Number(l.attrs["FRAME-RATE"])) : null;
    return `${l.height ? `${l.height}p` : l.name || "?"}${fps ? fps : ""}`;
  };

  // MediaCapabilities `powerEfficient` is Chromium's hint for hardware decoding; it is an
  // inference, not a measurement of the decoder actually in use.
  function refreshDecoderHint(level) {
    const codec = level && level.videoCodec;
    if (!codec || !navigator.mediaCapabilities || !navigator.mediaCapabilities.decodingInfo) {
      decodeCapLabel = "—";
      return;
    }
    const fps = level.attrs && level.attrs["FRAME-RATE"] ? Number(level.attrs["FRAME-RATE"]) : 30;
    const key = `${codec}|${level.width}x${level.height}|${fps}|${level.bitrate}`;
    if (key === decodeCapKey) return;
    decodeCapKey = key;
    decodeCapLabel = "查詢中…";
    navigator.mediaCapabilities
      .decodingInfo({
        type: "media-source",
        video: {
          contentType: `video/mp4; codecs="${codec}"`,
          width: level.width || 1920,
          height: level.height || 1080,
          bitrate: level.bitrate || 6000000,
          framerate: fps,
        },
      })
      .then((r) => {
        if (decodeCapKey !== key) return;
        decodeCapLabel = !r.supported
          ? "不支援"
          : `${r.powerEfficient ? "硬體解碼（推測）" : "軟體解碼（推測）"}${r.smooth ? "" : "，可能不順暢"}`;
      })
      .catch(() => {
        if (decodeCapKey === key) decodeCapLabel = "查詢失敗";
      });
  }

  function collectPlaybackStats() {
    const hls = activeHls;
    const q = playerEl.getVideoPlaybackQuality ? playerEl.getVideoPlaybackQuality() : {};
    const dpr = window.devicePixelRatio || 1;
    const level = hls && hls.levels && hls.currentLevel >= 0 ? hls.levels[hls.currentLevel] : null;
    const top = hls && hls.levels && hls.levels.length
      ? hls.levels.reduce((a, b) => ((b.bitrate || 0) > (a.bitrate || 0) ? b : a))
      : null;
    refreshDecoderHint(level);
    let bufferAhead = "—";
    try {
      const b = playerEl.buffered;
      if (b.length) bufferAhead = `${(b.end(b.length - 1) - playerEl.currentTime).toFixed(1)}s`;
    } catch (_e) {
      /* buffered can throw while detached */
    }
    const latency = hls && typeof hls.latency === "number" && hls.latency > 0 ? `${hls.latency.toFixed(1)}s` : "—";
    // Evidence for latency questions: the playlist's advertised vs real segment length and the
    // latency hls.js is aiming for.
    const details = level && level.details;
    const segInfo = details && details.live
      ? `${(details.averagetargetduration || 0).toFixed(1)}s / 宣告 ${details.targetduration || "—"}s`
      : "—";
    const targetLatency =
      hls && typeof hls.targetLatency === "number" ? `${hls.targetLatency.toFixed(1)}s` : "—";
    return {
      "實際解析度": playerEl.videoWidth ? `${playerEl.videoWidth}x${playerEl.videoHeight}` : "—",
      "顯示區域": `${Math.round(playerEl.clientWidth * dpr)}x${Math.round(playerEl.clientHeight * dpr)} (${dpr}x)`,
      "目前畫質": level ? `${levelLabel(level)}（${hls.autoLevelEnabled ? "自動" : "手動"}）` : "—",
      "最高可用": top ? `${levelLabel(top)}（${fmtMbps(top.bitrate)}）` : "—",
      "位元率(宣告)": level ? fmtMbps(level.bitrate) : "—",
      "編碼 影/音": level ? `${level.videoCodec || "—"} / ${level.audioCodec || "—"}` : "—",
      "解碼方式": decodeCapLabel,
      "頻寬估計": hls ? fmtMbps(hls.bandwidthEstimate) : "—",
      "緩衝": bufferAhead,
      "延遲": latency,
      "目標延遲": targetLatency,
      "區段時長(實/宣告)": segInfo,
      "延遲設定": latencyNote || "—",
      "掉幀": `${q.droppedVideoFrames || 0} / ${q.totalVideoFrames || 0}`,
      "播放速率": `${playerEl.playbackRate}x`,
      "編碼策略": codecPolicyNote || "—",
      "掉幀保護": resolveDropGuard().text,
      "A/V Offset": "未量測",
      "CC": lastFragCc === null ? "—" : lastFragCc,
      "Position": `${Number(playerEl.currentTime.toFixed(1))}s`,
    };
  }

  setInterval(() => {
    if (!isStreamLoaded || diagOverlay.classList.contains("hidden")) return;
    window.__RILLCAST_UI__.updateDiagnostics(collectPlaybackStats());
  }, 1000);

  sendIpc({ cmd: "ready" });
})();
