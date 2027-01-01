#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use alloc::string::String;
use bt_hci::cmd::info;
use bt_hci::controller::ExternalController;
use chrono::DateTime;
use chrono::DurationRound;
use chrono::FixedOffset;
use chrono::NaiveDateTime;
use chrono::NaiveTime;
use chrono::Utc;
use defmt::{error, info};
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_hal::clock::CpuClock;
use esp_hal::ram;
use esp_hal::rtc_cntl::Rtc;
use esp_hal::rtc_cntl::sleep::LowPower;
use esp_hal::rtc_cntl::sleep::RtcSleepConfig;
use esp_hal::timer::timg::TimerGroup;
use esp_hal::{rtc_cntl::WakeupSource, system::wakeup_cause};
use esp_println as _;
use esp_radio::ble::controller::BleConnector;
use trouble_host::prelude::*;
use ui::info_screen::UpdateTime;
use ui::info_screen::{InfoConfig, InfoScreen};

use crate::display::{EPDisplay, prepare_for_deep_sleep};
use crate::panel::{EPD_SOURCE_BYTES, EPD_STRIDE, framebuffer_to_panel, region_to_windows};

mod display;
mod panel;
mod request_handler;

#[panic_handler]
fn panic(panic_info: &core::panic::PanicInfo) -> ! {
    error!("{}", panic_info);
    loop {}
}

extern crate alloc;

const CONNECTIONS_MAX: usize = 1;
const L2CAP_CHANNELS_MAX: usize = 1;

#[ram(unstable(rtc_fast, persistent))]
static mut LAST_UPDATE_US: i64 = 0; // UTC timestamp in microseconds

struct Config {
    timezone: chrono::FixedOffset,
    info_config: InfoConfig,
}

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[derive(PartialEq, Debug, Clone, Copy)]
enum UpdateType {
    FullRefresh,
    RefreshFromWifi,
    MinuteUpdate,
}

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    // generator version: 1.3.0
    // generator parameters: --chip esp32s3 -o esp32s3-wroom-1-octal-psram -o unstable-hal -o alloc -o wifi -o embassy -o ble-trouble -o defmt -o ci -o vscode

    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // The following pins are used to bootstrap the chip. They are available
    // for use, but check the datasheet of the module for more information on them.
    // - GPIO0
    // - GPIO3
    // - GPIO45
    // - GPIO46
    // These GPIO pins are in use by some feature of the module and should not be used.
    let _ = peripherals.GPIO27;
    let _ = peripherals.GPIO28;
    let _ = peripherals.GPIO29;
    let _ = peripherals.GPIO30;
    let _ = peripherals.GPIO31;
    let _ = peripherals.GPIO32;
    let _ = peripherals.GPIO33;
    let _ = peripherals.GPIO34;
    let _ = peripherals.GPIO35;
    let _ = peripherals.GPIO36;
    let _ = peripherals.GPIO37;

    // The allocator tries regions in the order they are added, so PSRAM goes
    // first: ordinary allocations (Slint, strings, parsed responses) land
    // there, and internal RAM is left to the Wi-Fi/BLE drivers, which ask for
    // it explicitly and fail with `OutOfMemory` once it is used up.
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram);
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 65552);
    // COEX needs more RAM - so we've added some more
    esp_alloc::heap_allocator!(size: 64 * 1024);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);

    info!("Embassy initialized!");

    // TODO: Spawn some tasks
    let _ = spawner;

    let display_config = Config {
        timezone: chrono::FixedOffset::west_opt(-1 * 3600).unwrap(),
        info_config: InfoConfig {
            bus_station_code: 600011,
            bus_route_group_number: 6,
            route_name: String::from("BEŽIGRAD"),
            odp_uprn: 53265,
        },
    };

    let mut ep_display = EPDisplay::<EPD_SOURCE_BYTES, { InfoScreen::HEIGHT }>::init(
        peripherals.SPI2,
        peripherals.GPIO12,
        peripherals.GPIO11,
        peripherals.GPIO7,
        peripherals.GPIO47,
        peripherals.GPIO46,
        peripherals.GPIO45,
        peripherals.GPIO48,
    )
    .unwrap();

    info!("EPD initialized!");

    let rtc = Rtc::new(peripherals.RTC_TIMER);

    let reason = wakeup_cause();

    let mut last_update: Option<UpdateTime> = None;

    let update_type = if reason.contains(WakeupSource::Timer) {
        info!("Woke up!");
        let now: UpdateTime = now_from_rtc(&rtc)
            .unwrap()
            .with_timezone(&display_config.timezone)
            .naive_local()
            .into();
        last_update = time_from_epoch(unsafe { LAST_UPDATE_US }).map(|t| {
            t.with_timezone(&display_config.timezone)
                .naive_local()
                .into()
        });
        if let Some(last_update) = last_update {
            if !last_update.same_day(&now) {
                info!("New day, initializing!");
                UpdateType::FullRefresh
            } else if last_update.needs_full_update(&now) {
                info!("Need full update!");
                UpdateType::RefreshFromWifi
            } else {
                info!("Only minute update!");
                UpdateType::MinuteUpdate
            }
        } else {
            info!("No last update found, initializing!");
            UpdateType::FullRefresh
        }
    } else {
        info!("Didn't sleep, initializing!");
        UpdateType::FullRefresh
    };

    let mut info_screen = InfoScreen::new(display_config.info_config, last_update, || {
        core::time::Duration::from_micros(embassy_time::Instant::now().as_micros())
    })
    .unwrap();

    let mut framebuffer = [0u8; InfoScreen::FRAMEBUFFER_LEN];

    let mut image = [0; EPD_STRIDE * InfoScreen::HEIGHT];

    'update: {
        match update_type {
            UpdateType::RefreshFromWifi | UpdateType::FullRefresh => {
                let wifi_controller =
                    esp_radio::wifi::WifiController::new(peripherals.WIFI, Default::default())
                        .expect("Failed to initialize Wi-Fi controller");
                let request_handler = request_handler::start(wifi_controller);

                let epoch_us = request_handler::get_epoch_us().expect("SNTP time sync failed");
                rtc.set_current_time_us(epoch_us);
                let now_utc = now_from_rtc(&rtc).unwrap();
                let now = now_utc
                    .with_timezone(&display_config.timezone)
                    .naive_local();
                if update_type == UpdateType::RefreshFromWifi {
                    info_screen.minute_update(
                        &mut framebuffer,
                        last_update.expect("Should be available").datetime(),
                    );
                }
                unsafe {
                    LAST_UPDATE_US = now_utc.timestamp_micros();
                }

                let Some(region) = info_screen.full_update(&mut framebuffer, &request_handler, now)
                else {
                    break 'update;
                };
                let windows = region_to_windows(&region);
                if windows.is_empty() {
                    break 'update;
                }

                framebuffer_to_panel(&framebuffer, &mut image);

                if update_type == UpdateType::FullRefresh {
                    ep_display.init_display().await;
                    // Full refresh to white first, so nothing from before the reset ghosts through.
                    ep_display.clear_display().await;
                    ep_display.update().await;
                    ep_display.display(&image).await;
                    ep_display.update().await;
                } else {
                    ep_display.init_display().await;
                    ep_display.partial_update(&image, &windows).await;
                }
            }
            UpdateType::MinuteUpdate => {
                let now_utc = now_from_rtc(&rtc).unwrap();
                let now = now_utc
                    .with_timezone(&display_config.timezone)
                    .naive_local();
                info_screen.minute_update(
                    &mut framebuffer,
                    last_update
                        .expect("Should be available for minute update")
                        .datetime(),
                );
                unsafe {
                    LAST_UPDATE_US = now_utc.timestamp_micros();
                }
                let Some(region) = info_screen.minute_update(&mut framebuffer, now) else {
                    break 'update;
                };
                let windows = region_to_windows(&region);
                if windows.is_empty() {
                    break 'update;
                }
                framebuffer_to_panel(&framebuffer, &mut image);
                ep_display.init_display().await;
                ep_display.partial_update(&image, &windows).await;
            }
        }
    }

    ep_display.deep_sleep().await;
    prepare_for_deep_sleep(ep_display);
    let mut low_power = LowPower::new(peripherals.LPWR);

    // Do work, then arm wakeup and sleep (never returns)
    let now = now_from_rtc(&rtc).unwrap();
    let sleep_for = now.duration_trunc(chrono::Duration::minutes(1)).unwrap()
        + chrono::Duration::minutes(1)
        - now;
    low_power.set_wakeup_deadline(
        esp_hal::time::Instant::now()
            + esp_hal::time::Duration::from_millis(sleep_for.num_milliseconds() as u64),
    );
    info!("GOING TO SLEEP...");
    low_power.sleep_deep(RtcSleepConfig::deep());
    loop {}

    // for inspiration have a look at the examples at https://github.com/esp-rs/esp-hal/tree/esp-hal-v1.3.0/examples
}

fn now_from_rtc(rtc: &Rtc) -> Option<DateTime<Utc>> {
    let now_us = rtc.current_time_us() as i64;
    time_from_epoch(now_us)
}

fn time_from_epoch(now_us: i64) -> Option<DateTime<Utc>> {
    DateTime::<Utc>::from_timestamp_micros(now_us)
}
