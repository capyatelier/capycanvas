import test from 'node:test';
import assert from 'node:assert/strict';
import {chromeEnvironment, hideOtherGpus, mutterCommand} from './private-display.mjs';

const session = {
  HOME: '/home/painter', DISPLAY: ':0', WAYLAND_DISPLAY: 'wayland-0', XDG_RUNTIME_DIR: '/run/user/1000', XAUTHORITY: '/run/user/1000/xauth',
  XDG_CONFIG_HOME: '/home/painter/.config', DBUS_SESSION_BUS_ADDRESS: 'unix:path=/run/user/1000/bus', PATH: '/usr/bin',
};

test('a headed Chrome gets a private Wayland display, a scratch home and no X11 display', () => {
  const environment = chromeEnvironment({session, directory: '/scratch/run', name: 'capy-web-1'});
  assert.equal(environment.WAYLAND_DISPLAY, 'capy-web-1');
  assert.equal(environment.XDG_RUNTIME_DIR, '/scratch/run/runtime');
  assert.equal('DISPLAY' in environment, false);
  assert.equal('XAUTHORITY' in environment, false);
  assert.equal(environment.HOME, '/scratch/run/home');
  for (const variable of ['XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME'])
    assert.ok(environment[variable].startsWith('/scratch/run/home/'), variable);
  assert.notEqual(environment.DBUS_SESSION_BUS_ADDRESS, session.DBUS_SESSION_BUS_ADDRESS);
  assert.equal(environment.PATH, session.PATH);
});

test('a headless Chrome sees no display at all', () => {
  const environment = chromeEnvironment({session, directory: '/scratch/run'});
  assert.equal('DISPLAY' in environment, false);
  assert.equal('WAYLAND_DISPLAY' in environment, false);
  assert.equal(environment.HOME, '/scratch/run/home');
});

test('the launcher refuses to use the session display', () => {
  assert.throws(() => chromeEnvironment({session: {...session, XDG_RUNTIME_DIR: '/scratch/run/runtime'}, directory: '/scratch/run', name: 'wayland-0'}),
    /Refusing to run Chrome on the session display/);
});

test('the private compositor is headless Mutter on a unique Wayland socket without X11', () => {
  assert.deepEqual(mutterCommand('capy-web-1'),
    ['mutter', '--headless', '--wayland', '--no-x11', '--virtual-monitor=1440x900@60', '--wayland-display=capy-web-1']);
});

test('Chrome sees only the GPU the private compositor runs on', () => {
  const nodes = ['null', 'nvidia0', 'nvidia1', 'nvidia2', 'nvidiactl', 'nvidia-uvm', 'dri'];
  assert.deepEqual(hideOtherGpus(nodes, '1'), ['--ro-bind', '/dev/null', '/dev/nvidia0', '--ro-bind', '/dev/null', '/dev/nvidia2']);
});
