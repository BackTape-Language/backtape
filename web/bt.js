// Runs `bt run main.bt` (or `main.ez`) from the WebAssembly build of bt. The only file it can see is the
// program itself, so this is all of WASI that it needs.

class Exit {
  constructor(code) { this.code = code; }
}

const NOENT = 44, BADF = 8, FILE_FD = 4;

/** `write(text)` gets the output as it appears. `name` is `main.bt`, or `main.ez` for EZwrap. Returns the exit code. */
export function run(module, source, write, name = "main.bt") {
  const file = new TextEncoder().encode(source);
  const args = ["bt", "run", name].map((a) => new TextEncoder().encode(a + "\0"));
  const decoder = new TextDecoder();
  let memory, position = 0;
  const view = () => new DataView(memory.buffer);
  const bytes = (at, length) => new Uint8Array(memory.buffer, at, length);
  const isProgram = (at, length) => decoder.decode(bytes(at, length).slice()) === name;
  const each = (iovs, count, f) => {
    let total = 0;
    for (let i = 0; i < count; i++) {
      const at = view().getUint32(iovs + 8 * i, true), length = view().getUint32(iovs + 8 * i + 4, true);
      total += f(at, length);
    }
    return total;
  };
  const stat = (out, type, size) => {
    bytes(out, 64).fill(0);
    view().setUint8(out + 16, type);
    view().setBigUint64(out + 32, BigInt(size), true);
    return 0;
  };
  const wasi = {
    args_sizes_get(count, size) {
      view().setUint32(count, args.length, true);
      view().setUint32(size, args.reduce((n, a) => n + a.length, 0), true);
      return 0;
    },
    args_get(pointers, buffer) {
      for (const a of args) {
        view().setUint32(pointers, buffer, true);
        bytes(buffer, a.length).set(a);
        pointers += 4;
        buffer += a.length;
      }
      return 0;
    },
    environ_sizes_get(count, size) {
      view().setUint32(count, 0, true);
      view().setUint32(size, 0, true);
      return 0;
    },
    environ_get: () => 0,
    random_get(at, length) {
      for (let done = 0; done < length; done += 65536) {
        crypto.getRandomValues(bytes(at + done, Math.min(65536, length - done)));
      }
      return 0;
    },
    clock_time_get(_id, _precision, out) {
      view().setBigUint64(out, BigInt(Math.round(performance.now() * 1e6)), true);
      return 0;
    },
    // Only `sleep!` gets here. This runs in a worker, so waiting in place is fine.
    poll_oneoff(subscription, event, _count, happened) {
      const until = performance.now() + Number(view().getBigUint64(subscription + 24, true)) / 1e6;
      while (performance.now() < until);
      bytes(event, 32).fill(0);
      view().setBigUint64(event, view().getBigUint64(subscription, true), true);
      view().setUint32(happened, 1, true);
      return 0;
    },
    fd_prestat_get(fd, out) {
      if (fd !== 3) return BADF;
      view().setUint32(out, 0, true);
      view().setUint32(out + 4, 1, true);
      return 0;
    },
    fd_prestat_dir_name(_fd, at) {
      bytes(at, 1)[0] = "/".charCodeAt(0);
      return 0;
    },
    path_open(_dir, _flags, at, length, _oflags, _rights, _inherit, _fdflags, out) {
      if (!isProgram(at, length)) return NOENT;
      position = 0;
      view().setUint32(out, FILE_FD, true);
      return 0;
    },
    path_filestat_get: (_fd, _flags, at, length, out) => (isProgram(at, length) ? stat(out, 4, file.length) : NOENT),
    path_readlink: () => NOENT,
    path_unlink_file: () => NOENT,
    fd_filestat_get: (fd, out) => (fd === FILE_FD ? stat(out, 4, file.length) : stat(out, 2, 0)),
    fd_fdstat_get(fd, out) {
      bytes(out, 24).fill(0);
      view().setUint8(out, fd === FILE_FD ? 4 : fd === 3 ? 3 : 2);
      view().setBigUint64(out + 8, 0xffffffffn, true);
      view().setBigUint64(out + 16, 0xffffffffn, true);
      return 0;
    },
    fd_read(fd, iovs, count, done) {
      const total = each(iovs, count, (at, length) => {
        if (fd !== FILE_FD) return 0;
        const piece = file.subarray(position, position + length);
        bytes(at, piece.length).set(piece);
        position += piece.length;
        return piece.length;
      });
      view().setUint32(done, total, true);
      return 0;
    },
    fd_write(fd, iovs, count, done) {
      if (fd !== 1 && fd !== 2) return BADF;
      const total = each(iovs, count, (at, length) => {
        write(decoder.decode(bytes(at, length).slice(), { stream: true }));
        return length;
      });
      view().setUint32(done, total, true);
      return 0;
    },
    fd_close: () => 0,
    proc_exit(code) { throw new Exit(code); },
  };

  // What only packages and features call (folders, removing files) fails: the playground has neither.
  for (const { name } of WebAssembly.Module.imports(module)) wasi[name] ??= () => BADF;
  const instance = new WebAssembly.Instance(module, { wasi_snapshot_preview1: wasi });
  memory = instance.exports.memory;
  try {
    instance.exports._start();
    return 0;
  } catch (e) {
    if (e instanceof Exit) return e.code;
    write("bt: stopped: out of memory, or calls nested too deeply for the browser\n");
    return 1;
  }
}
