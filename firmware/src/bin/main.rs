#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use bt_hci::controller::ExternalController;
use chrono::NaiveTime;
use defmt::{error, info};
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_hal::clock::CpuClock;
use esp_hal::rtc_cntl::sleep::LowPower;
use esp_hal::rtc_cntl::sleep::RtcSleepConfig;
use esp_hal::timer::timg::TimerGroup;
use esp_println as _;
use esp_radio::ble::controller::BleConnector;
use trouble_host::prelude::*;
use ui::info_screen::{InfoConfig, InfoScreen};

use crate::display::EPDisplay;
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

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[derive(PartialEq, Debug, Clone, Copy)]
enum UpdateType {
    Initialize,
    FullUpdate,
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

    let update_type = UpdateType::Initialize;

    let mut now = chrono::NaiveDate::from_ymd_opt(2026, 12, 1)
        .unwrap()
        .and_time(NaiveTime::from_hms_opt(10, 00, 00).unwrap());

    let mut info_screen = InfoScreen::new(
        InfoConfig {
            bus_station_code: 600011,
            bus_route_group_number: 6,
            odp_uprn: 53265,
        },
        None,
        || core::time::Duration::from_micros(embassy_time::Instant::now().as_micros()),
    )
    .unwrap();

    let mut framebuffer = [0u8; InfoScreen::FRAMEBUFFER_LEN];

    let mut image = [0; EPD_STRIDE * InfoScreen::HEIGHT];

    'update: {
        match update_type {
            UpdateType::FullUpdate | UpdateType::Initialize => {
                let wifi_controller =
                    esp_radio::wifi::WifiController::new(peripherals.WIFI, Default::default())
                        .expect("Failed to initialize Wi-Fi controller");
                let request_handler = request_handler::start(wifi_controller);
                // find more examples https://github.com/embassy-rs/trouble/tree/main/examples/esp32
                let transport = BleConnector::new(peripherals.BT, Default::default()).unwrap();
                let ble_controller = ExternalController::<_, 1>::new(transport);
                let mut resources: HostResources<
                    _,
                    DefaultPacketPool,
                    CONNECTIONS_MAX,
                    L2CAP_CHANNELS_MAX,
                > = HostResources::new();
                let _stack = trouble_host::new(ble_controller, &mut resources);

                let Some(region) = info_screen.full_update(&mut framebuffer, &request_handler, now)
                else {
                    break 'update;
                };
                let windows = region_to_windows(&region);
                if windows.is_empty() {
                    break 'update;
                }

                framebuffer_to_panel(&framebuffer, &mut image);

                if update_type == UpdateType::Initialize {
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
    let mut low_power = LowPower::new(peripherals.LPWR);

    // Do work, then arm wakeup and sleep (never returns)
    // low_power.set_wakeup_deadline(Instant::now() + esp_hal::time::Duration::from_secs(60));
    info!("GOING TO SLEEP...");
    low_power.sleep_deep(RtcSleepConfig::deep());
    loop {}

    // for inspiration have a look at the examples at https://github.com/esp-rs/esp-hal/tree/esp-hal-v1.3.0/examples
}
