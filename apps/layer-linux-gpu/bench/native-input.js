// SPDX-License-Identifier: MIT OR Apache-2.0
// Test-only virtual pointer through Mutter -> Wayland -> the app. Run ONLY inside
// an isolated dbus-run-session + headless Mutter, never on a user's desktop.
const {Gio, GLib} = imports.gi;
const sessionBus = Gio.DBus.session;
// The private monitor is configured by workspace-motion.sh. RemoteDesktop's
// touch positions are stream pixels; Mutter divides them by monitor scale.
// Relative pointer motion and the test fixtures use logical desktop units.
const touchScale = Number(GLib.getenv('LAYER_MOTION_SCALE') || 1);
if (!Number.isFinite(touchScale) || touchScale < 1 || touchScale > 4)
    throw new Error('Expected private monitor scale 1..4');
if (!GLib.getenv('WAYLAND_DISPLAY')?.startsWith('layer-bench-'))
    throw new Error('Requires an isolated layer-bench-* Wayland display');
const output = GLib.getenv('LAYER_NATIVE_INPUT_DIR');
if (!output) throw new Error('Set LAYER_NATIVE_INPUT_DIR to an empty temporary directory');
// Optional lossless captures of the actual composited monitor, including GSK's
// incremental window damage. WidgetPaintable.render_texture cannot test that.
const captureDir = GLib.getenv('LAYER_NATIVE_CAPTURE_DIR');
imports.searchPath.unshift(GLib.path_get_dirname(imports.system.programPath));
const {WindowCapture} = imports['window-capture'];
const stillCapture = new WindowCapture(captureDir);
const recordingCapture = new WindowCapture(captureDir);
let captureFailure;
const recording = {name: null, samples: [], timer: 0, events: [], sink: null};
const pullRecorded = () => {
    for (let sample; (sample = recording.sink.try_pull_sample(0));)
        recording.samples.push({sample, ns: GLib.get_monotonic_time() * 1000});
};
const startRecording = (name, monitor, maximized = false) => {
    const validName = monitor ? /^[a-z0-9-]+$/ : /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
    if (!captureDir || typeof name !== 'string' || !validName.test(name) || recording.name)
        throw Error('Invalid native recording request');
    if (!recordingCapture.active) recordingCapture.begin(name, maximized, true, monitor);
    if (recordingCapture.error) throw recordingCapture.error;
    if (GLib.get_monotonic_time() >= recordingCapture.active.deadline)
        throw Error(`Compositor recording timed out: ${name}`);
    const sink = recordingCapture.active.sink;
    if (!sink?.last_sample) return false;
    recording.name = name;
    recording.sink = sink;
    recording.samples = [{sample: sink.try_pull_sample(0) ?? sink.last_sample, ns: GLib.get_monotonic_time() * 1000}];
    recording.events = [];
    recording.timer = GLib.timeout_add(GLib.PRIORITY_HIGH, 2, () => {
        pullRecorded();
        return GLib.SOURCE_CONTINUE;
    });
    return true;
};
const stopRecording = () => {
    if (!recording.name) throw Error('No native recording is active');
    GLib.source_remove(recording.timer);
    pullRecorded();
    if (recordingCapture.error) throw recordingCapture.error;
    const {Gst, GstVideo} = imports.gi;
    const directory = `${captureDir}/${recording.name}`;
    GLib.mkdir_with_parents(directory, 0o755);
    const frames = recording.samples.map(({sample, ns}, index) => {
        const info = GstVideo.VideoInfo.new_from_caps(sample.get_caps());
        const buffer = sample.get_buffer();
        const [ok, map] = buffer.map(Gst.MapFlags.READ);
        if (!ok) throw Error('Cannot map recorded frame');
        GLib.file_set_contents(`${directory}/${String(index).padStart(4, '0')}.rgb`, map.data);
        buffer.unmap(map);
        return {pts_ns: buffer.pts, pulled_ns: ns, width: info.width, height: info.height, stride: info.stride[0], format: sample.get_caps().get_structure(0).get_string('format')};
    });
    GLib.file_set_contents(`${directory}/frames.json`, JSON.stringify(frames));
    GLib.file_set_contents(`${directory}/events.json`, JSON.stringify(recording.events));
    print(`Recorded ${frames.length} compositor frames: ${recording.name}`);
    recordingCapture.close();
    recording.name = null;
    recording.samples = [];
    recording.sink = null;
};
const ready = Gio.File.new_for_path(`${output}/ready`);
if (ready.query_exists(null)) throw new Error('Use a fresh output directory');
const loop = new GLib.MainLoop(null, false);
const nativeTest = ARGV.find(a => a.startsWith('--native-test='))?.slice('--native-test='.length);
if (nativeTest && !/^[a-z0-9_]+$/.test(nativeTest)) throw new Error('Use one exact native test name');
if (!nativeTest) throw new Error('Pass --native-test=<name>');
const motionCadence = [
    'native_workspace_motion_input', 'native_workspace_tab_motion_input',
    'native_workspace_drop_sizes', 'native_workspace_drag_edges',
    'native_color_panel_input', 'native_column_stack_input', 'native_workspace_resize_input',
    'native_column_panel_bridge_input',
    'native_column_panel_bridge_motion',
    'native_column_panel_bridge_transitions',
].includes(nativeTest);
const nativeTestTimeout = Number(GLib.getenv('LAYER_NATIVE_TEST_TIMEOUT_MS') ?? 180000);
if (!Number.isFinite(nativeTestTimeout) || nativeTestTimeout <= 0) throw new Error('LAYER_NATIVE_TEST_TIMEOUT_MS must be positive and finite');
// A captured executable lets correctness runs identify their exact build and
// avoids an unrelated release rebuild. The ordinary cargo route remains usable.
const capturedExecutable = GLib.getenv('LAYER_NATIVE_TEST_EXECUTABLE');
const testExecutable = capturedExecutable && GLib.canonicalize_filename(capturedExecutable, null);
const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.NONE});
// Column stacks include the real storage lifecycle: maintenance must preserve
// open projections and retained controls while ordinary motion stays incremental.
const storage = GLib.getenv('CAPY_STORAGE_DIR');
if (ARGV.includes('--native-storage')) GLib.mkdir_with_parents(`${storage}/data/workspaces`, 0o700);
if (ARGV.includes('--native-recovery')) GLib.mkdir_with_parents(`${storage}/state/sessions`, 0o700);
const cargoPackage = 'layer-linux-gpu';
const launch = [
    ...([
        'cargo', 'test', '--release', '-p', cargoPackage, nativeTest,
        '--', '--ignored', '--test-threads=1', '--nocapture',
    ]),
];
const listing = Gio.Subprocess.new(
    testExecutable ? [testExecutable, '--list'] : ['cargo', 'test', '--locked', '--release', '-p', cargoPackage, '--', '--list'],
    Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE,
);
const [, stdout, stderr] = listing.communicate_utf8(null, null);
if (!listing.get_successful()) throw Error(`Cannot list native tests: ${stderr}`);
const matches = stdout.split('\n').filter(line => line.endsWith(': test'))
    .map(line => line.slice(0, -6)).filter(name => name.split('::').at(-1) === nativeTest);
if (matches.length !== 1) throw Error(`Expected exactly one native test named ${nativeTest}, found ${matches.length}`);
launch[5] = matches[0];
launch.push('--exact');
if (testExecutable) {
    launch.splice(0, 7, testExecutable, launch[5]);
    launcher.set_cwd('apps/layer-linux-gpu');
}
let tabletProxy;
if (ARGV.includes('--tablet')) {
    tabletProxy = Gio.Subprocess.new(['python3', 'apps/layer-linux-gpu/bench/tablet-proxy.py'], Gio.SubprocessFlags.NONE);
    const socket = Gio.File.new_for_path(`${GLib.getenv('XDG_RUNTIME_DIR')}/layer-bench-tablet`);
    for (let attempt = 0; attempt < 200 && !socket.query_exists(null); attempt++) GLib.usleep(10000);
    if (!socket.query_exists(null)) throw Error('Tablet proxy did not start');
    launcher.setenv('WAYLAND_DISPLAY', 'layer-bench-tablet', true);
}
const process = launcher.spawnv(launch);
let passed = false;
process.wait_async(null, (p, result) => {
    p.wait_finish(result);
    if (stillCapture.active || recordingCapture.active) captureFailure ??= Error('Test exited during compositor capture');
    stillCapture.close();
    recordingCapture.close();
    passed = p.get_successful() && !captureFailure && !stillCapture.error && !recordingCapture.error;
    tabletProxy?.force_exit();
    loop.quit();
});
GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
    if (!ready.query_exists(null)) return GLib.SOURCE_CONTINUE;
    const dest = 'org.gnome.Mutter.RemoteDesktop', iface = `${dest}.Session`;
    const call = (path, name, method, signature, values) => sessionBus.call_sync(
        dest, path, name, method, new GLib.Variant(signature, values), null,
        Gio.DBusCallFlags.NONE, 3000, null,
    ).deep_unpack();
    const session = call('/org/gnome/Mutter/RemoteDesktop', dest, 'CreateSession', '()', [])[0];
    const send = (method, signature, values) => call(session, iface, method, signature, values);
    const id = call(session, 'org.freedesktop.DBus.Properties', 'Get', '(ss)', [iface, 'SessionId'])[0].deep_unpack();
    const cast = 'org.gnome.Mutter.ScreenCast';
    const castCall = (path, name, method, signature, values) => sessionBus.call_sync(
        cast, path, name, method, new GLib.Variant(signature, values), null,
        Gio.DBusCallFlags.NONE, 3000, null,
    ).deep_unpack();
    const path = castCall('/org/gnome/Mutter/ScreenCast', cast, 'CreateSession', '(a{sv})',
        [{'remote-desktop-session-id': new GLib.Variant('s', id)}])[0];
    const touchStream = castCall(path, `${cast}.Session`, 'RecordMonitor', '(sa{sv})',
        ['', captureDir ? {'cursor-mode': new GLib.Variant('u', 0)} : {}])[0];
    send('Start', '()', []);
    send('NotifyPointerMotionRelative', '(dd)', [-10000, -10000]);
    // Creating Mutter's virtual touchscreen announces a new seat capability.
    // Let the app bind wl_touch before the first test contact is delivered.
    send('NotifyTouchDown', '(sudd)', [touchStream, 0, 0, 0]);
    send('NotifyTouchUp', '(u)', [0]);
    // Announce the virtual keyboard before testing activation. Otherwise
    // the first key can arrive before the app binds the new wl_keyboard.
    send('NotifyKeyboardKeysym', '(ub)', [0xffe1, true]);
    send('NotifyKeyboardKeysym', '(ub)', [0xffe1, false]);
    let step = 0, events = null, index = 0, trace = [], resumeAt = 0, pen = 0;
    const interval = Number(GLib.getenv('LAYER_NATIVE_EVENT_MS') || (motionCadence ? 4 : 60));
    if (!Number.isInteger(interval) || interval < 1 || interval > 1000)
        throw Error('LAYER_NATIVE_EVENT_MS must be an integer from 1 to 1000');
    const tracing = GLib.getenv('LAYER_NATIVE_INPUT_TRACE') === '1';
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, interval, () => {
        if (GLib.get_monotonic_time() < resumeAt) return GLib.SOURCE_CONTINUE;
        if (Gio.File.new_for_path(`${output}/finished`).query_exists(null)) {
            stillCapture.close();
            recordingCapture.close();
            send('Stop', '()', []);
            return GLib.SOURCE_REMOVE;
        }
        if (!events) {
            const file = Gio.File.new_for_path(`${output}/step-${step}.json`);
            if (!file.query_exists(null)) return GLib.SOURCE_CONTINUE;
            const [, bytes] = file.load_contents(null);
            events = JSON.parse(new TextDecoder().decode(bytes));
            index = 0;
            trace = [];
        }
        if (index === events.length) {
            if (tracing) GLib.file_set_contents(`${output}/trace-${step}.json`, JSON.stringify(trace));
            GLib.file_set_contents(`${output}/done-${step++}`, 'done');
            events = null;
        } else {
            const event = events[index++];
            if (tracing) trace.push({ns: GLib.get_monotonic_time() * 1000, event});
            if ('capture_window' in event || event.capture || event.record_window || event.record_start || event.record_stop) {
                try {
                    if (event.record_stop) stopRecording();
                    else if (event.record_window || event.record_start) {
                        const {name, maximized = false} = event.record_window ?? {name: event.record_start};
                        if (!startRecording(name, !event.record_window, maximized)) index--;
                    } else if (!stillCapture.capture(event.capture_window ?? {name: event.capture, monitor: true, maximized: false})) index--;
                } catch (error) {
                    captureFailure = error;
                    process.force_exit();
                    return GLib.SOURCE_REMOVE;
                }
                return GLib.SOURCE_CONTINUE;
            }
            if ('wait_ms' in event) {
                if (!Number.isFinite(event.wait_ms) || event.wait_ms < 0 || event.wait_ms > 10000)
                    throw Error('Native event wait must be 0..10000 ms');
                resumeAt = GLib.get_monotonic_time() + event.wait_ms * 1000;
                return GLib.SOURCE_CONTINUE;
            }
            if (event.key) {
                send('NotifyKeyboardKeysym', '(ub)', [event.key, event.down]);
                return GLib.SOURCE_CONTINUE;
            }
            if (event.touch) {
                if (event.touch === 'up') send('NotifyTouchUp', '(u)', [event.slot ?? 0]);
                else send(event.touch === 'down' ? 'NotifyTouchDown' : 'NotifyTouchMotion',
                    '(sudd)', [touchStream, event.slot ?? 0, ...event.point.map(v => v * touchScale)]);
                return GLib.SOURCE_CONTINUE;
            }
            if (event.pen) {
                if (!tabletProxy) throw Error('Pen contacts require --tablet');
                GLib.file_set_contents(`${output}/pen-${pen++}.json`, JSON.stringify(event));
                return GLib.SOURCE_CONTINUE;
            }
            if (event.point) {
                // Touch, tablet input and native popups can reposition the
                // pointer. Correctness fixtures need actual desktop points,
                // not deltas from a stale pre-popup mouse position.
                send('NotifyPointerMotionAbsolute', '(sdd)',
                    [touchStream, ...event.point.map(v => v * touchScale)]);
            }
            if (event.wheel) send('NotifyPointerAxisDiscrete', '(ui)', event.wheel);
            if ('down' in event) send('NotifyPointerButton', '(ib)', [event.button ?? 272, event.down]);
            if (recording.name) recording.events.push({ns: GLib.get_monotonic_time() * 1000, event});
        }
        return GLib.SOURCE_CONTINUE;
    });
    return GLib.SOURCE_REMOVE;
});
GLib.timeout_add(GLib.PRIORITY_DEFAULT, nativeTestTimeout, () => {
    process.force_exit();
    loop.quit();
    return GLib.SOURCE_REMOVE;
});
loop.run();
stillCapture.close();
recordingCapture.close();
if (captureFailure || stillCapture.error || recordingCapture.error)
    throw captureFailure || stillCapture.error || recordingCapture.error;
if (!passed) throw new Error('Native input benchmark failed');
