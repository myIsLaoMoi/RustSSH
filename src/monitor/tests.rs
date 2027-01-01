use super::*;
use linux::parse;

pub(crate) fn demo(tick: u64, processes: bool) -> String {
    let extra = if processes {
        "@processes\n 105 32.2 112640 worker pool\n 15 0.2 523000 database\n 1 0.0 4000 init\n"
    } else {
        ""
    };
    let busy = 1000 + tick * 40 + (tick % 3) * 20;
    let idle = 3000 + tick * 200 - (busy - 1000);
    let up = 1900000 + tick * 21000 + (tick % 4) * 4000;
    let down = 3200000 + tick * 50000 + (tick % 5) * 9000;
    let read = 400 + tick * 50;
    let write = 300 + tick * 100;
    let time = 2800000 + tick * 2;
    let avail = 5000000 + (tick % 5) * 200000;
    format!(
        "@system\nLinux 6.8.0 x86_64 GNU/Linux\n\"Ubuntu 24.04 LTS\"\n@time\n{time}.00 40.00\n@load\n0.45 0.70 1.20 1/125 456\n@cpu\ncpu  {busy} 0 0 {idle} 0 0 0 0 80 0\n4\n@memory\nMemTotal: 8388608\nMemAvailable: {avail}\n@network\nlo: 100 0 0 0 0 0 0 0 20\neth0: {down} 4 0 0 0 0 0 0 {up} 5 0 0 0 0 0 0\n@io\n/sys/block/vda {read} {write}\n@mounts\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/vda2 104857600 31457280 73400320 30% /home/user data\ntmpfs 1000 5 995 1% /run\n/dev/vda1 52428800 26214400 26214400 50% /\n{extra}@end\n"
    )
}
pub(crate) fn response(cmd: &[u8], tick: u64) -> Option<String> {
    [false, true]
        .into_iter()
        .find(|&processes| cmd == linux::command(processes).as_bytes())
        .map(|processes| demo(tick, processes))
}
impl Panel {
    pub(crate) fn sampling(&self) -> bool {
        self.tx.borrow().seconds > 0
    }
    pub(crate) fn reading(&self) -> Option<f32> {
        self.history.back()?.cpu
    }
    pub(crate) fn failed(&self) -> bool {
        self.error.is_some()
    }
    pub(crate) fn has_data(&self) -> bool {
        self.sample.is_some()
    }
    pub(crate) fn show_processes(&mut self) {
        self.processes = true;
        self.change_view();
    }
    pub(crate) fn process_count(&self) -> usize {
        self.sample.as_ref().map_or(0, |s| s.processes.len())
    }
}
fn sample(t: u64) -> Sample {
    parse(demo(t, true).as_bytes()).unwrap()
}
#[test]
fn linux_units_and_deltas() {
    let a = sample(0);
    let b = sample(1);
    assert_eq!(a.os, "Ubuntu 24.04 LTS");
    assert_eq!(a.cores, 4);
    assert_eq!(a.memory.total, 8 * 1024 * 1024 * 1024);
    assert_eq!(a.memory.available, Some(5000000 * 1024));
    assert_eq!(a.load, Some([0.45, 0.7, 1.2]));
    assert_eq!(a.mounts.len(), 2);
    assert_eq!(a.mounts[0].path, "/");
    assert_eq!(a.mounts[1].path, "/home/user data");
    let first = a.point(None);
    assert!(first.cpu.is_none() && first.net.is_none() && first.io.is_none());
    let next = b.point(Some(&a));
    assert_eq!(next.cpu, Some(0.3));
    assert_eq!(next.net, Some([29500., 12500.]));
    assert_eq!(next.io, Some([12800., 25600.]));
    assert!(a.point(Some(&b)).cpu.is_none());
}
#[test]
fn tolerate_missing_fields_and_counter_reset() {
    let s = demo(1, false)
        .replace(
            "MemAvailable: 5200000",
            "MemFree: 4000\nCached: 500\nBuffers: 100",
        )
        .replace("eth0: 3259000", "eth0: 0")
        .replace("/sys/block/vda 450 400", "")
        .replace("0.45 0.70", "NaN 0.70");
    let b = parse(s.as_bytes()).unwrap();
    assert_eq!(b.memory.available, Some(4600 * 1024));
    assert!(b.load.is_none());
    let point = b.point(Some(&sample(0)));
    assert!(point.io.is_none() && point.net.is_none());
    assert_eq!(b.processes.len(), 0);
    assert!(!b.processes_requested);
    for s in [
        "",
        "@end",
        &demo(0, false).replace("@end", ""),
        &demo(1, false).replace("cpu  ", "x "),
    ] {
        assert!(parse(s.as_bytes()).is_err());
    }
}
#[test]
fn process_sorting_and_bounds() {
    let (mut p, _) = pair(Default::default());
    p.sample = Some(sample(1));
    assert!(p.sample.as_ref().unwrap().processes_requested);
    for (order, pid) in [(Order::Cpu, 105), (Order::Memory, 15), (Order::Pid, 1)] {
        p.order = order;
        p.sort();
        let first = &p.sample.as_ref().unwrap().processes[0];
        assert_eq!(first.pid, pid);
        if pid == 105 {
            assert_eq!(first.name, "worker pool");
        }
    }
    let s = demo(0, true).replace("@end", &format!("{}@end", "2 0.0 1234 test\n".repeat(4200)));
    let sample = parse(s.as_bytes()).unwrap();
    assert!(sample.truncated);
    assert_eq!(sample.processes.len(), 4096);
}
#[test]
fn inactive_and_stale_samples_never_mix() {
    let (mut p, mut service) = pair(Default::default());
    assert_eq!(service.settings.borrow().seconds, 0);
    p.set_active(true);
    let cfg = *service.settings.borrow_and_update();
    assert_eq!(cfg.seconds, 2);
    assert!(!cfg.processes);
    for n in 0..75 {
        service
            .tx
            .try_send(Report(cfg.generation, Ok(sample(n))))
            .unwrap();
        p.poll();
    }
    assert_eq!(p.history.len(), HISTORY);
    p.set_active(false);
    assert_eq!(service.settings.borrow().seconds, 0);
    p.set_active(true);
    service
        .tx
        .try_send(Report(cfg.generation, Ok(sample(76))))
        .unwrap();
    p.poll();
    assert!(p.history.is_empty() && p.sample.is_none());
    p.interval = 5;
    p.configure();
    assert_eq!(service.settings.borrow().seconds, 5);
    p.set_active(false);
    assert_eq!(service.settings.borrow().seconds, 0);
}
#[test]
fn command_is_fixed_and_minimal() {
    let cmd = linux::command(false);
    assert!(!cmd.contains("ps -eo") && !cmd.contains('\r'));
    let extra = linux::command(true);
    assert!(extra.contains("rss=,comm=") && !extra.contains("args="));
}

#[test]
fn resize_and_collapse_monitor() {
    use egui::{Event, PointerButton, pos2, vec2};
    let ctx = egui::Context::default();
    let (mut p, _service) = pair(ctx.clone());
    p.set_active(true);
    p.sample = Some(sample(2));
    let frame = |p: &mut Panel, events: Vec<Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(1080., 700.))),
            events,
            ..Default::default()
        };
        let mut left = 0.;
        ctx.run_ui(input, |ui| {
            if p.active {
                show(ui, "localhost", "已连接", Some(p));
            }
            left = ui.available_rect_before_wrap().left();
            egui::CentralPanel::default().show(ui, |_| {});
        })
        .textures_delta
        .clear();
        left
    };
    frame(&mut p, vec![]);
    let start = frame(&mut p, vec![]);
    let edge = pos2(start - 1., 300.);
    let wider = edge + vec2(80., 0.);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(&mut p, vec![Event::PointerMoved(edge), button(edge, true)]);
    frame(&mut p, vec![Event::PointerMoved(wider)]);
    frame(&mut p, vec![button(wider, false)]);
    assert!(frame(&mut p, vec![]) > start + 60.);
    p.set_active(false);
    assert!(frame(&mut p, vec![]) < 1.);
}
