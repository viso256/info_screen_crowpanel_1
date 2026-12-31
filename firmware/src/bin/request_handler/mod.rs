//! Blocking HTTP(S) [`RequestHandler`] for the UI.
//!
//! [`RequestHandler::handle_request`] is synchronous, but networking on the
//! ESP32 is async (`embassy-net`). If the caller blocked inside the main
//! executor while the network stack ran on that same executor, nothing would
//! ever make progress. So the network stack, Wi-Fi connection management and
//! an HTTP worker run on their own embassy executor inside a separate esp-rtos
//! thread with a higher priority than the main thread. The handler passes the
//! URL to the worker over a channel and blocks until the reply arrives; the
//! scheduler preempts the blocked caller whenever the network thread has work.

use core::net::{IpAddr, SocketAddr};

use alloc::string::String;
use alloc::vec::Vec;

use allocator_api2::vec::Vec as AllocVec;

use defmt::{Debug2Format, info, warn};
use embassy_executor::Spawner;
use embassy_net::dns::{DnsQueryType, DnsSocket};
use embassy_net::tcp::client::{TcpClient, TcpClientState};
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{Runner, Stack, StackResources};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Timer, with_timeout};
use esp_alloc::ExternalMemory;
use esp_hal::rng::Rng;
use esp_radio::wifi::sta::StationConfig;
use esp_radio::wifi::{AuthenticationMethodConfig, Config, Interface, WifiController};
use esp_rtos::embassy::Executor;
use esp_rtos::thread::{Stack as ThreadStack, ThreadSpawner};
use reqwless::client::{HttpClient, TlsConfig, TlsVerify};
use reqwless::request::Method;
use sntpc::{NtpContext, get_time};
use sntpc_net_embassy::UdpSocketWrapper;
use sntpc_time_embassy::EmbassyTimestampGenerator;
use static_cell::{ConstStaticCell, StaticCell};
use ui::info_screen::RequestHandler;

/// Wi-Fi credentials, taken from the environment at build time.
const WIFI_SSID: &str = env!("WIFI_SSID");
const WIFI_PASSWORD: &str = env!("WIFI_PASSWORD");

/// Whole request budget: waiting for the network, DNS, TLS handshake and body.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Pause before reconnecting after a failed connection or a disconnect.
const RECONNECT_DELAY: Duration = Duration::from_secs(5);

/// A TLS record can carry up to 16 KiB of plaintext plus header/tag overhead.
const TLS_READ_BUFFER_LEN: usize = 16_640;
/// Only small GET requests are sent.
const TLS_WRITE_BUFFER_LEN: usize = 4096;
/// Response headers and body must fit in here (largest response today is
/// the waste-collection page at ~19 KiB).
const RESPONSE_BUFFER_LEN: usize = 48 * 1024;

const TCP_BUFFER_LEN: usize = 4096;
/// The network thread's stack. Task futures live in the executor's static
/// task storage, so this only has to hold the deepest poll call chain, which
/// is the TLS handshake (P-256 key exchange, hashing).
const NET_THREAD_STACK_LEN: usize = 32 * 1024;
/// Higher than the main thread (0), so it runs while the caller waits.
const NET_THREAD_PRIORITY: usize = 1;

static REQUESTS: Channel<CriticalSectionRawMutex, String, 1> = Channel::new();
static RESPONSES: Channel<CriticalSectionRawMutex, Option<String>, 1> = Channel::new();
static TIME_RESPONSES: Channel<CriticalSectionRawMutex, Result<u64, &'static str>, 1> =
    Channel::new();

static NET_THREAD_STACK: ConstStaticCell<ThreadStack<NET_THREAD_STACK_LEN>> =
    ConstStaticCell::new(ThreadStack::new());

/// Blocking request handler backed by the network thread started in [`start`].
///
/// Requests are served one at a time, in order.
#[derive(Clone, Copy)]
pub struct EspRequestHandler {
    _started: (),
}

impl RequestHandler for EspRequestHandler {
    fn handle_request(&self, url: &str) -> Option<String> {
        info!("GET {}", url);
        let response = embassy_futures::block_on(async {
            REQUESTS.send(String::from(url)).await;
            RESPONSES.receive().await
        });
        if response.is_none() {
            warn!("Request failed: {}", url);
        }
        response
    }
}

/// Fetches the current Unix epoch in microseconds via SNTP.
pub fn get_epoch_us() -> Result<u64, &'static str> {
    embassy_futures::block_on(TIME_RESPONSES.receive())
}

/// Starts Wi-Fi, the network stack and the HTTP worker on their own thread,
/// and returns a handler that sends requests to it.
///
/// Connecting happens in the background: requests made before the link is up
/// wait for it (within [`REQUEST_TIMEOUT`]).
pub fn start(controller: WifiController<'static>) -> EspRequestHandler {
    let device = Interface::station();

    ThreadSpawner::from_static(NET_THREAD_STACK.take())
        .with_name("net")
        .with_priority(NET_THREAD_PRIORITY)
        .spawn(move || {
            static EXECUTOR: StaticCell<Executor> = StaticCell::new();
            EXECUTOR
                .init(Executor::new())
                .run(move |spawner| spawn_tasks(spawner, controller, device));
        })
        .detach();

    EspRequestHandler { _started: () }
}

fn spawn_tasks(spawner: Spawner, controller: WifiController<'static>, device: Interface) {
    static STACK_RESOURCES: StaticCell<StackResources<3>> = StaticCell::new();
    static TCP_STATE: StaticCell<TcpClientState<1, TCP_BUFFER_LEN, TCP_BUFFER_LEN>> =
        StaticCell::new();

    let seed = random_u64();
    let (stack, runner) = embassy_net::new(
        device,
        embassy_net::Config::dhcpv4(Default::default()),
        STACK_RESOURCES.init(StackResources::new()),
        seed,
    );
    let tcp_state = TCP_STATE.init(TcpClientState::new());

    spawner.spawn(connection_task(controller).unwrap());
    spawner.spawn(net_task(runner).unwrap());
    spawner.spawn(http_task(stack, tcp_state).unwrap());
    spawner.spawn(time_task(stack).unwrap());
}

/// Keeps the station connected, reconnecting after drops.
#[embassy_executor::task]
async fn connection_task(mut controller: WifiController<'static>) {
    let station = StationConfig::default()
        .with_ssid(WIFI_SSID.try_into().expect("WIFI_SSID is too long"))
        .with_authentication(AuthenticationMethodConfig::WpaWpa2Personal(
            WIFI_PASSWORD
                .try_into()
                .expect("WIFI_PASSWORD is too long"),
        ));
    controller
        .set_config(&Config::Station(station))
        .expect("Invalid Wi-Fi station config");

    loop {
        if controller.is_connected() {
            let disconnected = controller.wait_for_disconnect_async().await;
            warn!("Wi-Fi disconnected: {}", Debug2Format(&disconnected));
            Timer::after(RECONNECT_DELAY).await;
        }

        info!("Connecting to Wi-Fi \"{}\"", WIFI_SSID);
        match controller.connect_async().await {
            Ok(_) => info!("Wi-Fi connected"),
            Err(error) => {
                warn!("Wi-Fi connection failed: {}", Debug2Format(&error));
                info!("{}", esp_alloc::HEAP.stats());
                Timer::after(RECONNECT_DELAY).await;
            }
        }
    }
}

#[embassy_executor::task]
async fn net_task(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

#[embassy_executor::task]
async fn time_task(stack: Stack<'static>) {
    let result = with_timeout(REQUEST_TIMEOUT, async {
        stack.wait_config_up().await;

        let ntp_ips = stack
            .dns_query("pool.ntp.org", DnsQueryType::A)
            .await
            .map_err(|_| "DNS lookup failed")?;
        let server_ip: IpAddr = (*ntp_ips.first().ok_or("No DNS records")?).into();
        let server_addr = SocketAddr::new(server_ip, 123);

        let mut rx_meta = [PacketMetadata::EMPTY; 2];
        let mut tx_meta = [PacketMetadata::EMPTY; 2];
        let mut rx_buf = [0u8; 128];
        let mut tx_buf = [0u8; 128];

        let mut socket =
            UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
        socket.bind(0).map_err(|_| "UDP bind failed")?;

        let socket_wrapper = UdpSocketWrapper::from(socket);
        let context = NtpContext::new(EmbassyTimestampGenerator::default());
        let ntp_time = get_time(server_addr, &socket_wrapper, context)
            .await
            .map_err(|_| "SNTP request failed")?;

        let frac_us = (u64::from(ntp_time.sec_fraction()) * 1_000_000) >> 32;
        Ok(u64::from(ntp_time.sec()) * 1_000_000 + frac_us)
    })
    .await
    .unwrap_or(Err("SNTP request timed out"));

    TIME_RESPONSES.send(result).await;
}

/// Serves requests from [`REQUESTS`], one at a time, answering on [`RESPONSES`].
#[embassy_executor::task]
async fn http_task(
    stack: Stack<'static>,
    tcp_state: &'static TcpClientState<1, TCP_BUFFER_LEN, TCP_BUFFER_LEN>,
) {
    let tcp = TcpClient::new(stack, tcp_state);
    let dns = DnsSocket::new(stack);

    // Explicitly in PSRAM: the global allocator fills internal RAM first, and
    // the Wi-Fi driver needs that internal RAM (it fails with `OutOfMemory`
    // when these ~70 KiB land there).
    let mut tls_read_buffer = psram_buffer(TLS_READ_BUFFER_LEN);
    let mut tls_write_buffer = psram_buffer(TLS_WRITE_BUFFER_LEN);
    let mut response_buffer = psram_buffer(RESPONSE_BUFFER_LEN);

    loop {
        let url = REQUESTS.receive().await;

        let request = async {
            if !stack.is_config_up() {
                info!("Waiting for network");
                stack.wait_config_up().await;
            }
            fetch(
                &tcp,
                &dns,
                &mut tls_read_buffer,
                &mut tls_write_buffer,
                &mut response_buffer,
                &url,
            )
            .await
        };
        let response = with_timeout(REQUEST_TIMEOUT, request)
            .await
            .unwrap_or_else(|_| {
                warn!("Request timed out");
                None
            });

        RESPONSES.send(response).await;
    }
}

async fn fetch(
    tcp: &TcpClient<'static, 1, TCP_BUFFER_LEN, TCP_BUFFER_LEN>,
    dns: &DnsSocket<'static>,
    tls_read_buffer: &mut [u8],
    tls_write_buffer: &mut [u8],
    response_buffer: &mut [u8],
    url: &str,
) -> Option<String> {
    // The data is public and read-only, and certificate verification would
    // need a CA bundle plus RSA support, so the server is not authenticated.
    let tls = TlsConfig::new(
        random_u64(),
        tls_read_buffer,
        tls_write_buffer,
        TlsVerify::None,
    );
    let mut client = HttpClient::new_with_tls(tcp, dns, tls);

    let mut request = client
        .request(Method::GET, url)
        .await
        .inspect_err(|error| warn!("Connecting failed: {}", error))
        .ok()?;
    let response = request
        .send(response_buffer)
        .await
        .inspect_err(|error| warn!("Sending request failed: {}", error))
        .ok()?;

    let status = response.status;
    if !status.is_successful() {
        warn!("HTTP status {}", status.0);
        return None;
    }

    let body = response
        .body()
        .read_to_end()
        .await
        .inspect_err(|error| warn!("Reading response failed: {}", error))
        .ok()?;
    info!("Received {} bytes", body.len());

    String::from_utf8(Vec::from(&body[..]))
        .inspect_err(|_| warn!("Response is not UTF-8"))
        .ok()
}

/// A zeroed buffer of `len` bytes in external PSRAM.
fn psram_buffer(len: usize) -> AllocVec<u8, ExternalMemory> {
    let mut buffer = AllocVec::with_capacity_in(len, ExternalMemory);
    buffer.resize(len, 0);
    buffer
}

fn random_u64() -> u64 {
    let rng = Rng::new();
    (u64::from(rng.random()) << 32) | u64::from(rng.random())
}
