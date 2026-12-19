//! Fluxwright: lease-based Chromium fleet for high-concurrency automation.
//!
//! This crate does not claim to be faster or lighter than Playwright, Puppeteer,
//! or any other tool. See `docs/COMPETITIVE_ANALYSIS.md`.

pub use fluxwright_core::netguard;
pub use fluxwright_core::{
    compare_images, decode_png, encode_mjpeg_avi, encode_png, expect_locator, expect_page,
    expect_poll, launch_retry_count, parse_proxy_url, validate_profile_name,
    validate_profile_namespace, with_timeout, AdaptiveConfig, Animations, ApiRequestContext,
    BrowserInfo, BrowserSource, Clock, ContextLease, Downloads, Engine as BrowserEngine,
    EngineBuilder, EngineConfig, Error, Frame, FrameLocator, JobOptions, LocalChromium, Locator,
    LocatorExpect, MetricsSnapshot, PageExpect, PageLease, Priority, ProfileInfo, ProfileStore,
    ProxyLease, ProxyPool, ProxyRotation, ProxyStatus, QueueFullMode, RecordVideoOptions,
    RemoteCdp, ResourcePreset, Result, RgbaImage, Route, RouteRequest, ToHaveScreenshotOptions,
    Tracing, TracingChunkOptions, TracingStartOptions, UrlPattern, Video, VideoRecorder,
    VisualDiff, COOKIE_BANNER_URL_PATTERNS,
};

pub use fluxwright_cdp::{
    download_to_file, fetch_url_bytes, filter_cookies, find_browser, find_channel, find_chrome,
    managed_browsers_dir, normalize_headers, parse_modifiers, sweep_stale_profiles,
    url_glob_matches, ApiRequestOptions, ApiResponse, AriaRef, AriaSnapshot, BindingCall,
    BoundingBox, CdpEvent, CdpSession, CdpSessionEvent, CheckOptions, ClickOptions, Clip,
    ClockInstallOptions, ClockTicks, ClockTime, ColorScheme, Connection, ConsoleMessage, Cookie,
    CookieFilter, Dialog, Download, Emulation, FileChooser, FileInput, FilePayload, FrameInfo,
    Fulfill, Geolocation, Har, HarBrowser, HarContent, HarContentPolicy, HarCreator, HarEntry,
    HarHeader, HarLog, HarMode, HarNotFound, HarPostData, HarQueryParam, HarRecorder, HarRequest,
    HarResponse, HarRouteOptions, HarRouter, HarTimings, HoverOptions, IgnoreDefaultArgs,
    ImageFormat, IndexedDbDatabase, IndexedDbIndex, IndexedDbRecord, IndexedDbStore,
    InterceptedRequest, LaunchOptions, LogEntry, MarkdownOptions, MouseButton, NetEvent, NetRequest,
    NetResponse, OriginStorage, Overrides, PageError, PdfMargin, PdfOptions, Proxy,
    RecordHarOptions, ResourceType, RoleOptions, RouteFetchHandle, RouteFetchOptions, RouteOptions,
    ScreenshotAnimations, ScreenshotCaret, ScreenshotOptions, ScriptTagOptions, SelectEntry,
    Selector, SnapshotOptions, StorageItem, StorageState, StyleTagOptions, WaitPolling, WaitState,
    WaitUntil, WebSocketEvent, Worker, WorkerEvent, FRAME_ID_PREFIX,
};

#[cfg(feature = "experimental-page")]
pub use fluxwright_core::{DocumentBackend, IsolatedError, IsolatedPage, PageBackend};

/// Opt-in one-shot Firefox jobs over WebDriver BiDi. No pool integration.
#[cfg(feature = "experimental-firefox")]
pub mod firefox;
