use aya::{
    maps::{PerfEventArray, perf::PerfEvent},
    programs::{UProbe, uprobe::UProbeScope},
    util::online_cpus,
};
use clap::Parser;
#[rustfmt::skip]
use log::{debug, error, info};
use serde::Serialize;
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use time_shredr_common::{
    EVENT_KIND_RECORD_BATCHES, EVENT_KIND_RECORDER_RECORD, EVENT_KIND_TICK, PohEvent,
    RECENT_EVENTS_LIMIT, RECENT_RECORD_CYCLES_LIMIT, RECENT_SLOTS_LIMIT, RECENT_TICKS_LIMIT,
    TICKS_PER_SLOT, kind_label,
};
use tokio::{io::unix::AsyncFd, signal, task};

const TARGET: &str = "/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator";
const SYMBOL_POH_TICK: &str = "_ZN12solana_entry3poh3Poh4tick17hdef92ea2f92866ecE";
const SYMBOL_POH_RECORDER_RECORD: &str =
    "_ZN10solana_poh12poh_recorder11PohRecorder6record17h034c4c0f2780a012E";
const SYMBOL_POH_RECORD_BATCHES: &str =
    "_ZN12solana_entry3poh3Poh14record_batches17hedd65e8e61472832E";
const DASHBOARD_HTML: &str = include_str!("dashboard.html");

#[derive(Debug, Parser)]
struct Opt {
    #[clap(short, long)]
    pid: Option<u32>,

    #[clap(long, default_value = "127.0.0.1")]
    host: String,

    #[clap(long, default_value_t = 3000)]
    port: u16,
}

#[derive(Default)]
struct AppState {
    total_ticks: u64,
    total_recorder_records: u64,
    total_record_batches: u64,
    total_record_cycles: u64,
    current_slot_index: u64,
    current_slot_tick: u64,
    current_slot_records: u64,
    last_tick_ns: Option<u64>,
    last_event_ns: Option<u64>,
    last_record_cycle_tick: Option<u64>,
    pending_record_ns: Option<u64>,
    current_slot_started_ns: Option<u64>,
    recent_tick_deltas_ms: VecDeque<f64>,
    recent_events: VecDeque<UiEvent>,
    recent_ticks: VecDeque<TickCell>,
    recent_slots: VecDeque<SlotSummary>,
    recent_record_cycles: VecDeque<RecordCycle>,
    next_event_id: u64,
}

struct SharedState {
    started_at: Instant,
    inner: Mutex<AppState>,
}

#[derive(Clone, Serialize)]
struct UiEvent {
    id: u64,
    kind: String,
    tick_number: u64,
    slot_index: u64,
    slot_tick: u64,
    gap_ms_from_previous: Option<f64>,
}

#[derive(Clone, Serialize)]
struct TickCell {
    tick_number: u64,
    slot_index: u64,
    slot_tick: u64,
}

#[derive(Clone, Serialize)]
struct SlotSummary {
    slot_index: u64,
    tick_count: u64,
    record_cycles: u64,
    duration_ms: Option<f64>,
}

#[derive(Clone, Serialize)]
struct RecordCycle {
    cycle_index: u64,
    slot_index: u64,
    tick_number: u64,
    ticks_since_previous_cycle: Option<u64>,
    recorder_to_batches_us: Option<f64>,
}

#[derive(Serialize)]
struct DashboardSnapshot {
    uptime_s: u64,
    totals: Totals,
    metrics: Metrics,
    current_slot: CurrentSlot,
    recent_ticks: Vec<TickCell>,
    recent_slots: Vec<SlotSummary>,
    recent_record_cycles: Vec<RecordCycle>,
    recent_events: Vec<UiEvent>,
}

#[derive(Serialize)]
struct Totals {
    ticks: u64,
    recorder_records: u64,
    record_batches: u64,
    record_cycles: u64,
}

#[derive(Serialize)]
struct Metrics {
    avg_tick_ms: Option<f64>,
    tick_rate_hz: Option<f64>,
    avg_slot_ms: Option<f64>,
    avg_ticks_between_records: Option<f64>,
    min_ticks_between_records: Option<u64>,
    max_ticks_between_records: Option<u64>,
}

#[derive(Serialize)]
struct CurrentSlot {
    slot_index: u64,
    tick_in_slot: u64,
    ticks_per_slot: u64,
    record_cycles: u64,
    progress: f64,
}

impl SharedState {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            inner: Mutex::new(AppState::default()),
        }
    }

    fn ingest(&self, event: PohEvent) {
        let mut state = self.inner.lock().unwrap();
        state.next_event_id += 1;
        let next_event_id = state.next_event_id;
        let gap_ms_from_previous = state
            .last_event_ns
            .map(|last| (event.ts_ns.saturating_sub(last)) as f64 / 1_000_000.0);
        state.last_event_ns = Some(event.ts_ns);

        match event.kind {
            EVENT_KIND_TICK => {
                state.total_ticks += 1;
                state.current_slot_tick += 1;
                if state.current_slot_started_ns.is_none() {
                    state.current_slot_started_ns = Some(event.ts_ns);
                }

                if let Some(last_tick_ns) = state.last_tick_ns {
                    let delta_ms = (event.ts_ns.saturating_sub(last_tick_ns)) as f64 / 1_000_000.0;
                    push_capped(
                        &mut state.recent_tick_deltas_ms,
                        delta_ms,
                        RECENT_TICKS_LIMIT,
                    );
                }
                state.last_tick_ns = Some(event.ts_ns);

                let tick_cell = TickCell {
                    tick_number: state.total_ticks,
                    slot_index: state.current_slot_index,
                    slot_tick: state.current_slot_tick,
                };
                push_capped(&mut state.recent_ticks, tick_cell, RECENT_TICKS_LIMIT);

                if state.current_slot_tick == TICKS_PER_SLOT {
                    let duration_ms = state
                        .current_slot_started_ns
                        .map(|start| (event.ts_ns.saturating_sub(start)) as f64 / 1_000_000.0);
                    let slot_summary = SlotSummary {
                        slot_index: state.current_slot_index,
                        tick_count: TICKS_PER_SLOT,
                        record_cycles: state.current_slot_records,
                        duration_ms,
                    };
                    push_capped(&mut state.recent_slots, slot_summary, RECENT_SLOTS_LIMIT);
                    state.current_slot_index += 1;
                    state.current_slot_tick = 0;
                    state.current_slot_records = 0;
                    state.current_slot_started_ns = None;
                }
            }
            EVENT_KIND_RECORDER_RECORD => {
                state.total_recorder_records += 1;
                state.pending_record_ns = Some(event.ts_ns);
            }
            EVENT_KIND_RECORD_BATCHES => {
                state.total_record_batches += 1;
                state.total_record_cycles += 1;
                state.current_slot_records += 1;

                let ticks_since_previous_cycle = state
                    .last_record_cycle_tick
                    .map(|last_tick| state.total_ticks.saturating_sub(last_tick));
                let recorder_to_batches_us = state
                    .pending_record_ns
                    .map(|start| (event.ts_ns.saturating_sub(start)) as f64 / 1_000.0);

                let record_cycle = RecordCycle {
                    cycle_index: state.total_record_cycles,
                    slot_index: state.current_slot_index,
                    tick_number: state.total_ticks,
                    ticks_since_previous_cycle,
                    recorder_to_batches_us,
                };
                push_capped(
                    &mut state.recent_record_cycles,
                    record_cycle,
                    RECENT_RECORD_CYCLES_LIMIT,
                );

                state.last_record_cycle_tick = Some(state.total_ticks);
                state.pending_record_ns = None;
            }
            _ => {}
        }

        let tick_number = state.total_ticks;
        let slot_index = state.current_slot_index;
        let slot_tick = state.current_slot_tick;
        push_capped(
            &mut state.recent_events,
            UiEvent {
                id: next_event_id,
                kind: kind_label(event.kind).to_string(),
                tick_number,
                slot_index,
                slot_tick,
                gap_ms_from_previous,
            },
            RECENT_EVENTS_LIMIT,
        );
    }

    fn snapshot(&self) -> DashboardSnapshot {
        let state = self.inner.lock().unwrap();
        let uptime_s = self.started_at.elapsed().as_secs();
        let avg_tick_ms = average_f64(&state.recent_tick_deltas_ms);
        let tick_rate_hz = avg_tick_ms.map(|delta| if delta > 0.0 { 1000.0 / delta } else { 0.0 });
        let avg_slot_ms = average_slots(&state.recent_slots);
        let (avg_ticks_between_records, min_ticks_between_records, max_ticks_between_records) =
            record_cycle_stats(&state.recent_record_cycles);

        DashboardSnapshot {
            uptime_s,
            totals: Totals {
                ticks: state.total_ticks,
                recorder_records: state.total_recorder_records,
                record_batches: state.total_record_batches,
                record_cycles: state.total_record_cycles,
            },
            metrics: Metrics {
                avg_tick_ms,
                tick_rate_hz,
                avg_slot_ms,
                avg_ticks_between_records,
                min_ticks_between_records,
                max_ticks_between_records,
            },
            current_slot: CurrentSlot {
                slot_index: state.current_slot_index,
                tick_in_slot: state.current_slot_tick,
                ticks_per_slot: TICKS_PER_SLOT,
                record_cycles: state.current_slot_records,
                progress: state.current_slot_tick as f64 / TICKS_PER_SLOT as f64,
            },
            recent_ticks: state.recent_ticks.iter().cloned().collect(),
            recent_slots: state.recent_slots.iter().cloned().collect(),
            recent_record_cycles: state.recent_record_cycles.iter().cloned().collect(),
            recent_events: state.recent_events.iter().cloned().collect(),
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let opt = Opt::parse();

    env_logger::init();

    let rlim = libc::rlimit {
        rlim_cur: libc::RLIM_INFINITY,
        rlim_max: libc::RLIM_INFINITY,
    };
    let ret = unsafe { libc::setrlimit(libc::RLIMIT_MEMLOCK, &rlim) };
    if ret != 0 {
        debug!("remove limit on locked memory failed, ret is: {ret}");
    }

    let dashboard_state = Arc::new(SharedState::new());
    let dashboard_url = format!("http://{}:{}/", opt.host, opt.port);
    spawn_dashboard_server(opt.host.clone(), opt.port, dashboard_state.clone());

    let mut ebpf = aya::Ebpf::load(aya::include_bytes_aligned!(concat!(
        env!("OUT_DIR"),
        "/time-shredr"
    )))?;

    let scope = match opt.pid.map(std::num::NonZeroU32::new) {
        Some(Some(pid)) => UProbeScope::OneProcess(pid),
        Some(None) => UProbeScope::CallingProcess,
        None => UProbeScope::AllProcesses,
    };
    attach_uprobe(&mut ebpf, "poh_tick", SYMBOL_POH_TICK, TARGET, scope)?;
    attach_uprobe(
        &mut ebpf,
        "poh_recorder_record",
        SYMBOL_POH_RECORDER_RECORD,
        TARGET,
        scope,
    )?;
    attach_uprobe(
        &mut ebpf,
        "poh_record_batches",
        SYMBOL_POH_RECORD_BATCHES,
        TARGET,
        scope,
    )?;

    let mut perf_array =
        PerfEventArray::try_from(ebpf.take_map("EVENTS").expect("failed to take EVENTS map"))?;

    for cpu in online_cpus().map_err(|err| err.1)? {
        let buf = perf_array.open(cpu, None)?;
        let async_buf = AsyncFd::with_interest(buf, tokio::io::Interest::READABLE)?;
        let state = dashboard_state.clone();

        task::spawn(async move {
            let mut async_buf = async_buf;
            loop {
                let mut guard = async_buf.readable_mut().await.unwrap();
                guard.get_inner_mut().for_each(|event| match event {
                    PerfEvent::Sample { head, tail } => {
                        let mut bytes = [0u8; core::mem::size_of::<PohEvent>()];
                        let mut copied = 0usize;

                        let head_copy_len = head.len().min(bytes.len());
                        bytes[..head_copy_len].copy_from_slice(&head[..head_copy_len]);
                        copied += head_copy_len;

                        if copied < bytes.len() {
                            let tail_copy_len = tail.len().min(bytes.len() - copied);
                            bytes[copied..copied + tail_copy_len]
                                .copy_from_slice(&tail[..tail_copy_len]);
                            copied += tail_copy_len;
                        }

                        if copied < bytes.len() {
                            error!(
                                "short perf sample for PohEvent: got {} bytes, expected {}",
                                head.len() + tail.len(),
                                bytes.len()
                            );
                            return;
                        }

                        let poh_event =
                            unsafe { (bytes.as_ptr() as *const PohEvent).read_unaligned() };
                        state.ingest(poh_event);
                    }
                    PerfEvent::Lost { count } => {
                        error!("lost {count} events");
                    }
                });
                guard.clear_ready();
            }
        });
    }

    info!("time-shredr dashboard live at {dashboard_url}");
    println!("Dashboard: {dashboard_url}");
    println!("Waiting for Ctrl-C...");

    signal::ctrl_c().await?;
    println!("Exiting...");

    Ok(())
}

fn attach_uprobe(
    ebpf: &mut aya::Ebpf,
    program_name: &str,
    symbol: &str,
    target: &str,
    scope: UProbeScope,
) -> anyhow::Result<()> {
    let program: &mut UProbe = ebpf.program_mut(program_name).unwrap().try_into()?;
    program.load()?;
    program.attach(symbol, target, scope)?;
    Ok(())
}

fn spawn_dashboard_server(host: String, port: u16, state: Arc<SharedState>) {
    thread::spawn(move || {
        let listener = TcpListener::bind((host.as_str(), port)).expect("bind dashboard listener");
        info!("dashboard server listening on http://{}:{}/", host, port);

        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let state = state.clone();
                    thread::spawn(move || {
                        if let Err(err) = handle_connection(stream, state) {
                            error!("dashboard connection error: {err}");
                        }
                    });
                }
                Err(err) => error!("dashboard accept error: {err}"),
            }
        }
    });
}

fn handle_connection(mut stream: TcpStream, state: Arc<SharedState>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    let mut buffer = [0u8; 2048];
    let read = stream.read(&mut buffer)?;
    if read == 0 {
        return Ok(());
    }

    let request = String::from_utf8_lossy(&buffer[..read]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");

    match path {
        "/" => write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            DASHBOARD_HTML.as_bytes(),
        ),
        "/snapshot" => {
            let body = serde_json::to_vec(&state.snapshot()).unwrap();
            write_response(&mut stream, "200 OK", "application/json", &body)
        }
        "/health" => write_response(&mut stream, "200 OK", "text/plain; charset=utf-8", b"ok"),
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"not found",
        ),
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn push_capped<T>(queue: &mut VecDeque<T>, value: T, limit: usize) {
    if queue.len() == limit {
        queue.pop_front();
    }
    queue.push_back(value);
}

fn average_f64(values: &VecDeque<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

fn average_slots(slots: &VecDeque<SlotSummary>) -> Option<f64> {
    let mut total = 0.0;
    let mut count = 0usize;
    for slot in slots {
        if let Some(duration_ms) = slot.duration_ms {
            total += duration_ms;
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some(total / count as f64)
    }
}

fn record_cycle_stats(cycles: &VecDeque<RecordCycle>) -> (Option<f64>, Option<u64>, Option<u64>) {
    let values: Vec<u64> = cycles
        .iter()
        .filter_map(|cycle| cycle.ticks_since_previous_cycle)
        .collect();
    if values.is_empty() {
        return (None, None, None);
    }

    let sum: u64 = values.iter().sum();
    let min = values.iter().min().copied();
    let max = values.iter().max().copied();
    (Some(sum as f64 / values.len() as f64), min, max)
}
