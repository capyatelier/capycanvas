// SPDX-License-Identifier: MIT OR Apache-2.0
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('./window-capture.js', import.meta.url), 'utf8');
const plain = value => JSON.parse(JSON.stringify(value));

function framePixels() {
    const width = 12, height = 10, stride = 56;
    const pixels = new Uint8Array(stride * height).fill(81);
    for (let y = 0; y < height; y++)
        for (let x = 0; x < width; x++) pixels[y * stride + x * 4 + 3] = 0;
    for (let y = 3; y <= 6; y++)
        for (let x = 4; x <= 7; x++) pixels.set([32, 64, 96, 128], y * stride + x * 4);
    pixels.set([20, 30, 40, 255], 4 * stride + 5 * 4);
    return {pixels, width, height, stride};
}

function harness(encoding = null) {
    const frame = framePixels();
    const state = {now: 0, sample: null, format: 'RGBA', signals: new Map(), calls: [], writes: [],
        pipelines: [], sessions: 0, mapped: 0, unmapped: 0,
        colorimetry: {primaries: 1, transfer: 4, matrix: 1, range: 0}};
    const Gst = {MapFlags: {READ: 1}, State: {PLAYING: 'playing', NULL: 'null'},
        StateChangeReturn: {FAILURE: 'failure', SUCCESS: 'success'}, init() {},
        parse_launch(command) {
            const pipeline = {command, actions: [], handler: null,
                get_by_name: () => ({try_pull_sample: () => state.sample}),
                get_bus() { return this; },
                add_signal_watch() { this.actions.push('watch'); },
                connect(_signal, handler) { this.handler = handler; this.actions.push('connect'); return 1; },
                disconnect() { this.handler = null; this.actions.push('disconnect'); },
                remove_signal_watch() { this.actions.push('unwatch'); },
                set_state(value) { this.actions.push(value); return state.startFailure && value === 'playing' ? 'failure' : 'success'; }};
            state.pipelines.push(pipeline);
            return pipeline;
        }};
    const session = {
        call_sync(_destination, path, _iface, method) {
            state.calls.push({path, method});
            if (method === 'RecordWindow' && state.recordFailure) throw Error('Window not found');
            if (method === 'Stop' && state.stopFailure) throw Error('Session stop failed');
            if (method === 'Start') {
                for (const sub of state.signals.values()) {
                    if (!sub.announced) sub.callback(null, null, null, null, null, {deep_unpack: () => [42]});
                    sub.announced = true;
                }
            }
            return {deep_unpack: () => method === 'CreateSession' ? [`/session/${++state.sessions}`] : ['/stream']};
        },
        signal_subscribe(_destination, _iface, _signal, _stream, _arg, _flags, callback) {
            const id = state.signals.size + 1;
            state.signals.set(id, {callback, announced: false});
            return id;
        },
        signal_unsubscribe(id) { assert.ok(state.signals.delete(id)); },
    };
    const GLib = {get_monotonic_time: () => state.now, Variant: class {}, Bytes: class {},
        mkdir_with_parents() {}, file_set_contents(path, value) { state.writes.push({path, value}); }};
    const context = vm.createContext({imports: {gi: {GLib, Gst, GstApp: {},
        Gio: {DBus: {session}, DBusCallFlags: {NONE: 0}, DBusSignalFlags: {NONE: 0}},
        GstVideo: {VideoInfo: {new_from_caps: () => ({...frame, stride: [frame.stride], colorimetry: state.colorimetry})}},
        GdkPixbuf: {Colorspace: {RGB: 0}, Pixbuf: {new_from_bytes: () => ({savev(path) {
            if (state.saveFailure) throw Error('PNG write failed');
            state.writes.push({path});
        }})}},
    }}});
    vm.runInContext(source, context);
    state.frame = {get_caps: () => ({get_structure: () => ({get_string: () => state.format})}),
        get_buffer: () => ({map() { state.mapped++; return [true, {data: frame.pixels}]; },
            unmap() { state.unmapped++; }})};
    return {context, state, frame, capture: new context.WindowCapture('/captures', encoding)};
}

function assertClosed(state, capture) {
    assert.equal(capture.active, null);
    assert.equal(state.signals.size, 0);
    for (const pipeline of state.pipelines)
        assert.deepEqual(pipeline.actions.slice(-3), ['disconnect', 'unwatch', 'null']);
    assert.equal(state.calls.at(-1).method, 'Stop');
}

test('crop keeps native alpha extents and padding, respects stride and converts premultiplied pixels', () => {
    const {context, frame} = harness();
    const result = context.cropWindowPixels(frame.pixels, frame.width, frame.height, frame.stride);
    assert.deepEqual(plain(result.metadata.crop), {x: 2, y: 1, width: 8, height: 8});
    assert.deepEqual(Array.from(result.pixels.slice((2 * 8 + 2) * 4, (2 * 8 + 2) * 4 + 4)), [64, 128, 191, 128]);
    assert.deepEqual(Array.from(result.pixels.slice((3 * 8 + 3) * 4, (3 * 8 + 3) * 4 + 4)), [20, 30, 40, 255]);
    assert.deepEqual(Array.from(result.pixels.slice(0, 4)), [0, 0, 0, 0]);
    assert.deepEqual(plain(result.metadata.alpha), {transparent: 48, partial: 15, opaque: 1, corners: [0, 0, 0, 0]});
});

test('crop rejects empty, opaque and clipped-shadow captures at every edge', () => {
    const {context, frame} = harness();
    const crop = pixels => context.cropWindowPixels(pixels, frame.width, frame.height, frame.stride);
    assert.throws(() => crop(new Uint8Array(frame.pixels.length)), /requires transparent corners/);
    assert.throws(() => crop(new Uint8Array(frame.pixels.length).fill(255)), /requires transparent corners/);
    for (const [x, y] of [[1, 4], [10, 4], [5, 1], [5, 8]]) {
        const clipped = frame.pixels.slice();
        clipped.set([0, 0, 0, 128], y * frame.stride + x * 4);
        assert.throws(() => crop(clipped), /clips its native shadow/);
    }
});

test('unsafe stems fail before creating any compositor resources', () => {
    const {state, capture} = harness();
    for (const stem of [null, 123, '', '../escape', 'upperCase', '-leading', 'trailing-', 'two--dashes', '_leading', 'trailing_', 'two__underscores'])
        assert.throws(() => capture.capture(stem), /Invalid native window capture/);
    assert.equal(state.calls.length, 0);
});

test('serialized command IDs retain underscores in capture names', () => {
    const {state, capture} = harness();
    state.sample = state.frame;
    assert.equal(capture.capture('inventory-settings-selection_brush'), true);
    assert.equal(state.writes[0].path, '/captures/inventory-settings-selection_brush.png');
    assertClosed(state, capture);
});

test('success writes matching PNG and metadata and cleans each independent session', () => {
    const {state, capture} = harness();
    state.sample = state.frame;
    for (const name of ['first-window', 'second-window']) {
        assert.equal(capture.capture(name), true);
        assertClosed(state, capture);
    }
    assert.equal(state.sessions, 2);
    assert.equal(state.mapped, 2);
    assert.equal(state.unmapped, 2);
    assert.equal(capture.error, null);
    assert.deepEqual(state.writes.map(write => write.path), ['/captures/first-window.png',
        '/captures/first-window.json', '/captures/second-window.png', '/captures/second-window.json']);
    const metadata = JSON.parse(state.writes[1].value);
    assert.deepEqual(metadata.dimensions, [8, 8]);
    assert.deepEqual(metadata.raw_size, [12, 10]);
    assert.deepEqual(metadata.colorimetry, state.colorimetry);
    assert.match(state.pipelines[0].command, /pipewiresrc path=42 ! video\/x-raw,format=BGRA ! videoconvert ! video\/x-raw,format=RGBA/);
});

test('monitor captures start independent streams and retain full RGB dimensions, colorimetry and encoding', () => {
    const {state, capture, frame} = harness('gamma22-on-srgb');
    state.format = 'RGB';
    for (const name of ['first-monitor', 'second-monitor']) {
        state.sample = null;
        assert.equal(capture.capture({name, maximized: false, monitor: true}), false);
        assert.equal(state.calls.at(-2).method, 'RecordMonitor');
        assert.match(state.pipelines.at(-1).command, /format=RGB ! appsink/);
        state.sample = state.frame;
        assert.equal(capture.capture({name, maximized: false, monitor: true}), true);
        const metadata = JSON.parse(state.writes.at(-1).value);
        assert.deepEqual(metadata, {raw_size: [frame.width, frame.height], dimensions: [frame.width, frame.height],
            colorimetry: state.colorimetry, pixel_encoding: 'gamma22-on-srgb'});
        assertClosed(state, capture);
    }
    assert.equal(state.sessions, 2);
});

test('SDR capture declares pixel encoding and retains negotiated stream colorimetry', () => {
    const {state, capture} = harness('gamma22-on-srgb');
    state.sample = state.frame;
    assert.equal(capture.capture('sdr-window'), true);
    const metadata = JSON.parse(state.writes.find(write => write.path.endsWith('.json')).value);
    assert.equal(metadata.pixel_encoding, 'gamma22-on-srgb');
    assert.deepEqual(metadata.colorimetry, state.colorimetry);
});

test('visual runner passes the capture producer supported encoding', () => {
    const runner = readFileSync(new URL('../../../tools/performance/workspace-motion.sh', import.meta.url), 'utf8');
    const encoding = runner.match(/export GDK_DEBUG=no-portals LAYER_NATIVE_CAPTURE_ENCODING=([^\s]+)/)?.[1];
    assert.ok(encoding, 'the visual capture branch declares its pixel interpretation');
    const {capture, state} = harness(encoding);
    state.sample = state.frame;
    assert.equal(capture.capture('runner-window'), true);
    assert.equal(JSON.parse(state.writes.find(write => write.path.endsWith('.json')).value).pixel_encoding, 'gamma22-on-srgb');
});

test('unknown capture pixel encoding is refused', () => {
    assert.throws(() => harness('pq'), /Unsupported capture pixel encoding/);
});

test('pending capture times out and releases pipeline, bus watch, signal and session', () => {
    const {state, capture} = harness();
    assert.equal(capture.capture('timeout'), false);
    state.now = 15000000;
    assert.throws(() => capture.capture('timeout'), /timed out: timeout/);
    assertClosed(state, capture);
    assert.equal(state.writes.length, 0);
});

test('explicit maximized capture preserves full opaque extent and stride', () => {
    const {context, state, frame, capture} = harness();
    for (let y = 0; y < frame.height; y++)
        for (let x = 0; x < frame.width; x++) frame.pixels.set([17, 29, 43, 255], y * frame.stride + x * 4);
    state.sample = state.frame;
    const pixels = context.cropWindowPixels(frame.pixels, frame.width, frame.height, frame.stride, true).pixels;
    assert.equal(pixels.length, frame.width * frame.height * 4);
    assert.deepEqual(Array.from(pixels.slice(frame.width * 4, frame.width * 4 + 4)), [17, 29, 43, 255]);
    assert.equal(capture.capture({name: 'maximized', maximized: true}), true);
    const metadata = JSON.parse(state.writes[1].value);
    assert.deepEqual(metadata.dimensions, [frame.width, frame.height]);
    assert.deepEqual(metadata.crop, {x: 0, y: 0, width: frame.width, height: frame.height});
    assert.deepEqual(metadata.alpha.corners, [255, 255, 255, 255]);
    assert.equal(metadata.alpha.opaque, frame.width * frame.height);
    assert.equal(metadata.maximized, true);
    assertClosed(state, capture);
});

test('maximized mode rejects transparent or partial pixels and closes resources', () => {
    for (const alpha of [0, 128]) {
        const {state, frame, capture} = harness();
        frame.pixels.fill(255);
        frame.pixels[3] = alpha;
        state.sample = state.frame;
        assert.throws(() => capture.capture({name: 'invalid-maximized', maximized: true}), /fully opaque full-extent/);
        assertClosed(state, capture);
        assert.equal(state.mapped, state.unmapped);
        assert.equal(state.writes.length, 0);
    }
});

test('pending capture identity includes mode and invalid modes create no session', () => {
    const {state, capture} = harness();
    assert.throws(() => capture.capture({name: 'invalid', maximized: 'yes'}), /Invalid native window capture mode/);
    assert.equal(state.calls.length, 0);
    assert.equal(capture.capture({name: 'same-name', maximized: true}), false);
    assert.throws(() => capture.capture('same-name'), /Another window capture is pending/);
    assertClosed(state, capture);
});

test('RecordWindow, pipeline startup and pipeline bus errors propagate with cleanup', () => {
    for (const failure of ['recordFailure', 'startFailure', 'busFailure']) {
        const {state, capture} = harness();
        if (failure === 'busFailure') {
            assert.equal(capture.capture('failure'), false);
            state.pipelines[0].handler(null, {parse_error: () => ['PipeWire failed', 'details']});
        } else state[failure] = true;
        assert.throws(() => capture.capture('failure'), /Window not found|Cannot start|PipeWire failed/);
        assertClosed(state, capture);
        assert.equal(state.writes.length, 0);
    }
});

test('format, empty-frame and PNG errors propagate, mapped buffers unmap and resources close', () => {
    for (const failure of ['format', 'empty', 'saveFailure']) {
        const {state, frame, capture} = harness();
        state.sample = state.frame;
        if (failure === 'format') state.format = 'RGB';
        else if (failure === 'empty') frame.pixels.fill(0);
        else state.saveFailure = true;
        assert.throws(() => capture.capture('failure'), /negotiate RGBA|requires transparent corners|PNG write failed/);
        assertClosed(state, capture);
        assert.equal(state.mapped, state.unmapped);
        assert.equal(state.writes.length, 0);
    }
});

test('process-finish cleanup is idempotent and session-stop errors remain failures', () => {
    const {state, capture} = harness();
    assert.equal(capture.capture('pending'), false);
    capture.close();
    assertClosed(state, capture);
    const calls = state.calls.length;
    capture.close();
    assert.equal(state.calls.length, calls);
    const second = harness();
    second.state.sample = second.state.frame;
    second.state.stopFailure = true;
    assert.throws(() => second.capture.capture('failure'), /Session stop failed/);
    assertClosed(second.state, second.capture);
});

test('native input opens still and recording streams only for their own capture commands', () => {
    const {context, state} = harness();
    const {Gio, GLib, Gst} = context.imports.gi;
    const environment = {WAYLAND_DISPLAY: 'layer-bench-test', LAYER_NATIVE_INPUT_DIR: '/steps',
        LAYER_NATIVE_CAPTURE_DIR: '/captures', LAYER_NATIVE_EVENT_MS: '16'};
    const commands = [{capture: 'before'}, {record_start: 'motion'}, {capture: 'during'}, {record_stop: true}];
    let ready = false, finish;
    const timers = new Map();
    Object.assign(GLib, {
        getenv: key => environment[key] ?? null, path_get_dirname: () => '.', source_remove() {},
        timeout_add(_priority, delay, callback) { timers.set(delay, callback); return delay; },
        MainLoop: class {
            quit() {}
            run() {
                ready = true;
                timers.get(100)();
                assert.equal(state.pipelines.length, 0, 'initializing remote input opens no media pipeline');
                const step = timers.get(16);
                step();
                assert.equal(state.pipelines.length, 1);
                assert.equal(state.pipelines[0].actions.at(-1), 'null');
                step();
                assert.equal(state.pipelines.length, 2);
                assert.equal(state.pipelines[1].actions.at(-1), 'playing');
                step();
                assert.equal(state.pipelines.length, 3);
                assert.equal(state.pipelines[2].actions.at(-1), 'null');
                step();
                assert.equal(state.pipelines[1].actions.at(-1), 'null');
                finish();
            }
        },
    });
    const child = {wait_async(_cancel, finished) { finish = () => finished(child); },
        wait_finish() {}, get_successful: () => true};
    Object.assign(Gio, {
        File: {new_for_path: path => ({
            query_exists: () => path.endsWith('/ready') ? ready : path.endsWith('/step-0.json'),
            load_contents: () => [true, new TextEncoder().encode(JSON.stringify(commands))],
        })}, SubprocessFlags: {NONE: 0}, SubprocessLauncher: class { spawnv() { return child; } },
    });
    const dbus = Gio.DBus.session.call_sync.bind(Gio.DBus.session);
    Gio.DBus.session.call_sync = (...args) => args[3] === 'Get'
        ? {deep_unpack: () => [{deep_unpack: () => 'remote-desktop-id'}]} : dbus(...args);
    const parse = Gst.parse_launch;
    Gst.parse_launch = command => {
        const pipeline = parse(command);
        let queued = true;
        pipeline.get_by_name = () => ({last_sample: state.frame, set_property() {},
            try_pull_sample() { const sample = queued ? state.frame : null; queued = false; return sample; }});
        return pipeline;
    };
    state.format = 'RGB';
    const imports = {gi: context.imports.gi, searchPath: [], system: {programPath: 'native-input.js'},
        'window-capture': {WindowCapture: context.WindowCapture}};
    vm.runInNewContext(readFileSync(new URL('./native-input.js', import.meta.url), 'utf8'),
        {imports, ARGV: ['--workspace-motion'], TextDecoder, print() {}});
    const written = state.writes.map(w => w.path);
    assert.ok(written.includes('/captures/before.png') && written.includes('/captures/during.png'));
    assert.ok(written.includes('/captures/motion/frames.json') && written.includes('/captures/motion/0000.rgb'));
});
