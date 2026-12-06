// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! USB serial log.

use nota_core::config::LogLevel;

/// The Wi-Fi components log the network name at info level, which must never reach the log;
/// they are limited to warnings.
pub const WIFI_TAGS: [&core::ffi::CStr; 6] = [
    c"wifi",
    c"wifi_init",
    c"phy_init",
    c"net80211",
    c"pp",
    c"esp_netif_handlers",
];

/// The codec component logs every open and close at info level, from the audio thread; they are
/// limited to warnings (the I2S driver's own error lines are handled in `audio`).
pub const CODEC_TAGS: [&core::ffi::CStr; 4] = [c"Adev_Codec", c"ES8311", c"I2S_IF", c"GPIO_If"];

/// The `log` filter for a configured level.
pub const fn level_filter(level: LogLevel) -> log::LevelFilter {
    match level {
        LogLevel::Error => log::LevelFilter::Error,
        LogLevel::Warn => log::LevelFilter::Warn,
        LogLevel::Info => log::LevelFilter::Info,
        LogLevel::Debug => log::LevelFilter::Debug,
    }
}

/// Sets the maximum level from the build configuration and limits the Wi-Fi and codec tags to warnings.
/// Release builds compile `debug` and `trace` out (`release_max_level_info`), so `Debug` only
/// takes effect in debug builds.
pub fn apply(level: LogLevel) {
    log::set_max_level(level_filter(level));
    for tag in WIFI_TAGS.into_iter().chain(CODEC_TAGS) {
        set_tag_level(tag, log::LevelFilter::Warn);
    }
}

/// Applies the ESP-IDF runtime patches and routes the `log` facade to the ESP-IDF logger.
/// Call once, early in `main`.
pub fn init() {
    esp_idf_svc::sys::link_patches();
    #[cfg(feature = "fieldlog")]
    tee::init();
    #[cfg(not(feature = "fieldlog"))]
    esp_idf_svc::log::EspLogger::initialize_default();
}

/// The ESP-IDF logger with a tee for the field log: every warning and error of an
/// allow-listed target is also handed to `fieldlog::warn`, cut at 120 characters. The logger's own
/// output is unchanged. Only the `fieldlog` build has it.
#[cfg(feature = "fieldlog")]
mod tee {
    use esp_idf_svc::log::{EspIdfLogFilter, EspIdfLogger};
    use log::{Level, Log, Metadata, Record};

    use crate::fieldlog;

    /// The characters of a message the log keeps.
    const MESSAGE_CHARS: usize = 120;

    struct Tee(EspIdfLogger<EspIdfLogFilter>);

    static TEE: Tee = Tee(EspIdfLogger::new(EspIdfLogFilter::new()));

    impl Log for Tee {
        fn enabled(&self, metadata: &Metadata) -> bool {
            self.0.enabled(metadata)
        }

        fn log(&self, record: &Record) {
            self.0.log(record);
            if record.level() > Level::Warn || !self.0.enabled(record.metadata()) {
                return;
            }
            let Some(target) = fieldlog::allowed_target(record.target()) else {
                return;
            };
            let message: String = record
                .args()
                .to_string()
                .chars()
                .take(MESSAGE_CHARS)
                .collect();
            if fieldlog::message_allowed(&message) {
                fieldlog::warn(target, record.level() == Level::Error, message);
            }
        }

        fn flush(&self) {}
    }

    pub fn init() {
        TEE.0.filter().initialize();
        if log::set_logger(&TEE).is_ok() {
            log::set_max_level(TEE.0.filter().get_max_level());
        }
    }
}

/// The level ESP-IDF currently applies to `tag`.
pub fn tag_level(tag: &core::ffi::CStr) -> log::LevelFilter {
    use esp_idf_svc::sys;
    // SAFETY: `tag` is NUL-terminated and outlives the call; the call only reads the level table.
    match unsafe { sys::esp_log_level_get(tag.as_ptr()) } {
        sys::esp_log_level_t_ESP_LOG_NONE => log::LevelFilter::Off,
        sys::esp_log_level_t_ESP_LOG_ERROR => log::LevelFilter::Error,
        sys::esp_log_level_t_ESP_LOG_WARN => log::LevelFilter::Warn,
        sys::esp_log_level_t_ESP_LOG_INFO => log::LevelFilter::Info,
        sys::esp_log_level_t_ESP_LOG_DEBUG => log::LevelFilter::Debug,
        _ => log::LevelFilter::Trace,
    }
}

/// Silences (or restores to the default level) one ESP-IDF log tag, for example the I2C driver's
/// NACK messages during a bus scan.
pub fn set_tag_silent(tag: &core::ffi::CStr, silent: bool) {
    use esp_idf_svc::sys;
    // SAFETY: `tag` is NUL-terminated and outlives the calls; the logger copies it.
    unsafe {
        let level = if silent {
            sys::esp_log_level_t_ESP_LOG_NONE
        } else {
            sys::esp_log_level_get(c"*".as_ptr())
        };
        sys::esp_log_level_set(tag.as_ptr(), level);
    }
}

/// Limits one ESP-IDF log tag to `level` and above (the Wi-Fi components log the network name at
/// info level, which must never reach the log).
pub fn set_tag_level(tag: &core::ffi::CStr, level: log::LevelFilter) {
    use esp_idf_svc::sys;
    let level = match level {
        log::LevelFilter::Off => sys::esp_log_level_t_ESP_LOG_NONE,
        log::LevelFilter::Error => sys::esp_log_level_t_ESP_LOG_ERROR,
        log::LevelFilter::Warn => sys::esp_log_level_t_ESP_LOG_WARN,
        log::LevelFilter::Info => sys::esp_log_level_t_ESP_LOG_INFO,
        log::LevelFilter::Debug => sys::esp_log_level_t_ESP_LOG_DEBUG,
        log::LevelFilter::Trace => sys::esp_log_level_t_ESP_LOG_VERBOSE,
    };
    // SAFETY: `tag` is NUL-terminated and outlives the call; the logger copies it.
    unsafe { sys::esp_log_level_set(tag.as_ptr(), level) };
}
