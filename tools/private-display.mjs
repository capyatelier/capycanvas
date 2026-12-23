import {spawn} from 'node:child_process';
import {randomBytes} from 'node:crypto';
import {closeSync, existsSync, openSync, readdirSync, readFileSync} from 'node:fs';
import {mkdir, readFile} from 'node:fs/promises';
import {once} from 'node:events';
import {dirname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const tools = dirname(fileURLToPath(import.meta.url));
const monitor = '1440x900@60';
const sessionSocket = environment => environment.WAYLAND_DISPLAY && resolve(environment.XDG_RUNTIME_DIR ?? '/', environment.WAYLAND_DISPLAY);

export const mutterCommand = name => ['mutter', '--headless', '--wayland', '--no-x11', `--virtual-monitor=${monitor}`, `--wayland-display=${name}`];

export function hideOtherGpus(nodes, selectedMinor) {
  const hidden = nodes.filter(node => /^nvidia\d+$/.test(node) && node !== `nvidia${selectedMinor}`);
  return hidden.flatMap(node => ['--ro-bind', '/dev/null', `/dev/${node}`]);
}

export function chromeEnvironment({session = process.env, directory, name}) {
  const home = join(directory, 'home');
  const runtime = join(directory, 'runtime');
  const environment = {
    ...session, HOME: home, XDG_RUNTIME_DIR: runtime, DBUS_SESSION_BUS_ADDRESS: `unix:path=${join(runtime, 'no-bus')}`,
    XDG_CONFIG_HOME: join(home, '.config'), XDG_CACHE_HOME: join(home, '.cache'),
    XDG_DATA_HOME: join(home, '.local', 'share'), XDG_STATE_HOME: join(home, '.local', 'state'),
  };
  for (const variable of ['DISPLAY', 'XAUTHORITY', 'WAYLAND_SOCKET', 'WAYLAND_DISPLAY']) delete environment[variable];
  if (name === undefined) return environment;
  environment.WAYLAND_DISPLAY = name;
  if (sessionSocket(environment) === sessionSocket(session)) throw Error(`Refusing to run Chrome on the session display ${sessionSocket(session)}`);
  return environment;
}

export function privateDisplayCommand(directory, name, session, timeout) {
  const command = [join(tools, 'private-display.sh'), directory, ...mutterCommand(name)];
  if (session.CAPY_GPU_LOCKED && session.CAPY_GPU_LOCKED === session.CAPY_BENCH_GPU) return command;
  return [join(tools, 'gpu-pick'), 'run', 'test', '--timeout', String(timeout / 1000), '--', ...command];
}

export async function startPrivateDisplay(directory, {session = process.env, timeout = 300000} = {}) {
  const name = `capy-web-${randomBytes(4).toString('hex')}`;
  const environment = chromeEnvironment({session, directory, name});
  await mkdir(environment.XDG_RUNTIME_DIR, {recursive: true, mode: 0o700});
  await mkdir(environment.HOME, {recursive: true});
  const log = openSync(join(directory, 'mutter.log'), 'w');
  const [program, ...args] = privateDisplayCommand(directory, name, session, timeout);
  const compositor = spawn(program, args, {env: environment, stdio: ['ignore', log, log], detached: true});
  closeSync(log);
  const exited = once(compositor, 'exit');
  const close = async () => {
    if (compositor.exitCode === null && compositor.signalCode === null) {
      process.kill(-compositor.pid, 'SIGTERM');
      await exited;
    }
  };
  const socket = join(environment.XDG_RUNTIME_DIR, name);
  for (const deadline = Date.now() + timeout; !existsSync(socket); await new Promise(resolve => setTimeout(resolve, 100))) {
    if (compositor.exitCode !== null || compositor.signalCode !== null || Date.now() > deadline) {
      await close();
      throw Error(`The private display did not start: ${(await readFile(join(directory, 'mutter.log'), 'utf8')).slice(-1000)}`);
    }
  }
  const bus = readFileSync(join(directory, 'gpu'), 'utf8').trim();
  const minor = readFileSync(`/proc/driver/nvidia/gpus/0000:${bus}/information`, 'utf8').match(/Device Minor:\s*(\d+)/)?.[1];
  const launcher = ['bwrap', '--die-with-parent', '--dev-bind', '/', '/', ...hideOtherGpus(readdirSync('/dev'), minor), '--'];
  return {environment, close, launcher};
}
