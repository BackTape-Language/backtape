//! Runs the IR directly: `bt run`, `.btb` files and `$` expressions.

use crate::ir::*;
use std::fs::File;
use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

/// The first mapped address; below it, every access is a fault.
const BASE: u64 = 0x10000;
/// Marks a function pointer.
const CODE: u64 = 1 << 56;
const MEMORY_LIMIT: usize = 2 << 30;
const FRAME_LIMIT: usize = 500_000;

/// For running a program while it is built: what it wrote so far, and what it may still use.
#[cfg(feature = "hypo")]
pub struct Ahead {
    pub said: Vec<(i64, Vec<u8>)>,
    /// The limit that was reached.
    pub limit: Option<&'static str>,
    steps: u64,
    room: usize,
}

#[cfg(feature = "hypo")]
impl Default for Ahead {
    fn default() -> Ahead {
        Ahead { said: Vec::new(), limit: None, steps: AHEAD_STEPS, room: AHEAD_OUTPUT }
    }
}

/// Five to ten seconds on an Apple M5 that is not busy.
#[cfg(feature = "hypo")]
const AHEAD_STEPS: u64 = 3_000_000_000;
#[cfg(feature = "hypo")]
const AHEAD_OUTPUT: usize = 1 << 20;
#[cfg(feature = "hypo")]
const AHEAD_MEMORY: usize = 256 << 20;
/// Far less than any thread of a compiled program has, so that one never runs out where this did not.
#[cfg(feature = "hypo")]
const AHEAD_STACK: usize = 1 << 20;

#[derive(Debug)]
pub enum Stop {
    Exit(i32),
    Fault(String),
}

struct Frame {
    func: usize,
    block: usize,
    ip: usize,
    /// Where this frame's registers start.
    base: usize,
    /// Register of the caller that receives the result.
    dst: Option<usize>,
}

pub struct Vm<'a> {
    module: &'a Module,
    pub mem: Vec<u8>,
    data_at: u64,
    bss_at: u64,
    files: Vec<Option<File>>,
    /// `$ read!` paths are relative to the source file.
    pub dir: PathBuf,
    /// Set while a fetched module's `$` runs: it may not open anything.
    pub no_files: bool,
    start: std::time::Instant,
    #[cfg(feature = "hypo")]
    pub ahead: Option<Ahead>,
}

fn fault<T>(msg: &str) -> Result<T, Stop> {
    Err(Stop::Fault(msg.to_string()))
}

impl<'a> Vm<'a> {
    pub fn new(module: &'a Module, args: &[String]) -> Vm<'a> {
        let data_at = BASE;
        let bss_at = (data_at + module.data.len() as u64 + 15) & !15;
        let mut mem = module.data.clone();
        mem.resize((bss_at - BASE) as usize + module.bss as usize, 0);
        let mut vm = Vm {
            module,
            mem,
            data_at,
            bss_at,
            files: Vec::new(),
            dir: PathBuf::new(),
            no_files: false,
            start: std::time::Instant::now(),
            #[cfg(feature = "hypo")]
            ahead: None,
        };
        // argv: an array of pointers to C strings, as an operating system would give it.
        let mut ptrs = Vec::new();
        for a in args {
            ptrs.push(BASE + vm.mem.len() as u64);
            vm.mem.extend_from_slice(a.as_bytes());
            vm.mem.push(0);
        }
        while !vm.mem.len().is_multiple_of(8) {
            vm.mem.push(0);
        }
        let argv = BASE + vm.mem.len() as u64;
        for p in ptrs {
            vm.mem.extend_from_slice(&p.to_le_bytes());
        }
        vm.mem.extend_from_slice(&[0; 8]);
        if module.bss >= 24 {
            let at = (bss_at - BASE) as usize;
            vm.mem[at + 8..at + 16].copy_from_slice(&(args.len() as u64).to_le_bytes());
            vm.mem[at + 16..at + 24].copy_from_slice(&argv.to_le_bytes());
        }
        vm
    }

    fn range(&self, addr: i64, len: usize) -> Result<usize, Stop> {
        let at = (addr as u64).wrapping_sub(BASE);
        if at < self.mem.len() as u64 && len <= self.mem.len() - at as usize {
            Ok(at as usize)
        } else {
            fault("memory fault: address outside the program")
        }
    }

    pub fn load(&self, addr: i64, size: u8) -> Result<i64, Stop> {
        let at = self.range(addr, size as usize)?;
        // Words 1 and 2 are the arguments.
        #[cfg(feature = "hypo")]
        if self.ahead.is_some() && (8..24).contains(&(addr as u64).wrapping_sub(self.bss_at)) {
            return fault("the arguments are not known yet");
        }
        let mut b = [0u8; 8];
        b[..size as usize].copy_from_slice(&self.mem[at..at + size as usize]);
        Ok(i64::from_le_bytes(b))
    }

    fn store(&mut self, addr: i64, v: i64, size: u8) -> Result<(), Stop> {
        let at = self.range(addr, size as usize)?;
        self.mem[at..at + size as usize].copy_from_slice(&v.to_le_bytes()[..size as usize]);
        Ok(())
    }

    pub fn bytes(&self, addr: i64, len: i64) -> Result<&[u8], Stop> {
        let len = usize::try_from(len).map_err(|_| Stop::Fault("memory fault: bad length".into()))?;
        if len == 0 {
            return Ok(&[]);
        }
        let at = self.range(addr, len)?;
        Ok(&self.mem[at..at + len])
    }

    fn path(&self, addr: i64) -> Result<PathBuf, Stop> {
        let at = self.range(addr, 1)?;
        let end = self.mem[at..].iter().position(|b| *b == 0).unwrap_or(0);
        Ok(self.dir.join(String::from_utf8_lossy(&self.mem[at..at + end]).as_ref()))
    }

    /// Stops a program that runs while it is built.
    #[cfg(feature = "hypo")]
    fn reached<T>(&mut self, limit: &'static str) -> Result<T, Stop> {
        self.ahead.as_mut().unwrap().limit = Some(limit);
        fault(limit)
    }

    fn system(&mut self, name: &str, a: &[i64]) -> Result<i64, Stop> {
        let arg = |i: usize| a.get(i).copied().unwrap_or(0);
        #[cfg(feature = "hypo")]
        if self.ahead.is_some() {
            match name {
                "write" => {
                    let bytes = self.bytes(arg(1), arg(2))?.to_vec();
                    let ahead = self.ahead.as_mut().unwrap();
                    let Some(left) = ahead.room.checked_sub(bytes.len()) else { return self.reached("it prints more than 1 MB") };
                    ahead.room = left;
                    match ahead.said.last_mut() {
                        Some((to, said)) if *to == arg(0) => said.extend(bytes),
                        _ => ahead.said.push((arg(0), bytes)),
                    }
                    return Ok(arg(2));
                }
                "alloc" if self.mem.len().saturating_add(arg(0).max(0) as usize) > AHEAD_MEMORY => {
                    return self.reached("it uses more than 256 MB of memory");
                }
                "isatty" => return Ok(0),
                "alloc" | "exit" | "ncpu" | "spawn" | "join" => {}
                _ => return fault("not known yet"),
            }
        }
        Ok(match name {
            "write" => {
                let bytes = self.bytes(arg(1), arg(2))?.to_vec();
                let ok = match arg(0) {
                    1 => {
                        let mut out = std::io::stdout().lock();
                        out.write_all(&bytes).and_then(|_| out.flush()).is_ok()
                    }
                    2 => std::io::stderr().write_all(&bytes).is_ok(),
                    fd => match self.files.get_mut((fd - 3) as usize).and_then(Option::as_mut) {
                        Some(f) => f.write_all(&bytes).is_ok(),
                        None => false,
                    },
                };
                if ok { arg(2) } else { -1 }
            }
            "read" => {
                let len = usize::try_from(arg(2)).unwrap_or(0).min(1 << 24);
                let at = self.range(arg(1), len)?;
                let buf = &mut self.mem[at..at + len];
                let got = match arg(0) {
                    0 => std::io::stdin().lock().read(buf),
                    fd => match self.files.get_mut((fd - 3) as usize).and_then(Option::as_mut) {
                        Some(f) => f.read(buf),
                        None => return Ok(-1),
                    },
                };
                got.map_or(-1, |n| n as i64)
            }
            "open" => {
                if self.no_files {
                    return fault("a fetched module cannot open files while it is compiled");
                }
                if arg(1) != 0 && crate::tryout::is_on() {
                    return fault("a tryout cannot change a file");
                }
                let path = self.path(arg(0))?;
                let file = match arg(1) {
                    0 => File::open(path),
                    2 => std::fs::OpenOptions::new().append(true).create(true).open(path),
                    _ => File::create(path),
                };
                match file {
                    Ok(f) => {
                        let slot = self.files.iter().position(Option::is_none).unwrap_or(self.files.len());
                        if slot == self.files.len() {
                            self.files.push(None);
                        }
                        self.files[slot] = Some(f);
                        slot as i64 + 3
                    }
                    Err(_) => -1,
                }
            }
            "exists" => {
                if self.no_files {
                    return fault("a fetched module cannot look for files while it is compiled");
                }
                std::path::Path::new(&self.path(arg(0))?).exists() as i64
            }
            "close" => {
                if let Some(f) = self.files.get_mut((arg(0) - 3).max(0) as usize) {
                    *f = None;
                }
                0
            }
            "alloc" => {
                let n = usize::try_from(arg(0)).unwrap_or(usize::MAX);
                let at = (self.mem.len() + 15) & !15;
                match at.checked_add(n) {
                    Some(end) if end <= MEMORY_LIMIT => {
                        self.mem.resize(end, 0);
                        BASE as i64 + at as i64
                    }
                    _ => 0,
                }
            }
            "exit" => return Err(Stop::Exit(arg(0) as i32)),
            "isatty" => (arg(0) == 1 && std::io::stdout().is_terminal()) as i64,
            "clock" => self.start.elapsed().as_millis() as i64 + 1,
            "sleep" => {
                std::thread::sleep(std::time::Duration::from_millis(arg(0).max(0) as u64));
                0
            }
            "ncpu" => 1,
            "spawn" | "join" => 0,
            _ => return fault("unknown interpreter call"),
        })
    }

    /// Runs `main`; the result is what it returns (used by `$`).
    pub fn run(&mut self) -> Result<i64, Stop> {
        let module = self.module;
        let mut regs: Vec<i64> = vec![0; module.funcs[module.main].nvregs as usize];
        let mut frames = vec![Frame { func: module.main, block: 0, ip: 0, base: 0, dst: None }];
        'frames: loop {
            let depth = frames.len();
            let frame = frames.last_mut().unwrap();
            let func = &module.funcs[frame.func];
            let base = frame.base;
            macro_rules! get {
                ($op:expr) => {
                    match $op {
                        Op::V(v) => regs[base + v as usize],
                        Op::C(c) => c,
                    }
                };
            }
            macro_rules! set {
                ($d:expr, $v:expr) => {{
                    let v = $v;
                    regs[base + $d as usize] = v;
                }};
            }
            loop {
                let block = &func.blocks[frame.block];
                while frame.ip < block.insts.len() {
                    let inst = &block.insts[frame.ip];
                    frame.ip += 1;
                    match *inst {
                        #[cfg(feature = "hypo")]
                        Inst::Lanes(..) | Inst::Entry(..) | Inst::Race(..) | Inst::Lane(..) | Inst::Pick(..) => unreachable!("only made right before machine code"),
                        Inst::Mov(d, a) => set!(d, get!(a)),
                        Inst::Bin(k, d, a, b) => match k.eval(get!(a), get!(b)) {
                            Some(v) => set!(d, v),
                            None => return fault("division fault"),
                        },
                        Inst::Un(k, d, a) => set!(d, k.eval(get!(a))),
                        Inst::Load(d, a, off, size) => set!(d, self.load(get!(a).wrapping_add(off), size)?),
                        Inst::Store(a, off, v, size) => self.store(get!(a).wrapping_add(off), get!(v), size)?,
                        Inst::Data(d, off) => set!(d, (self.data_at + off as u64) as i64),
                        Inst::Bss(d, off) => set!(d, (self.bss_at + off as u64) as i64),
                        Inst::FuncAddr(d, f) => set!(d, (CODE + f as u64) as i64),
                        Inst::Call(..) | Inst::CallPtr(..) => {
                            let (dst, callee, args) = match inst {
                                Inst::Call(dst, f, args) => (*dst, *f, args),
                                Inst::CallPtr(dst, p, args) => (*dst, (get!(*p) as u64).wrapping_sub(CODE) as usize, args),
                                _ => unreachable!(),
                            };
                            let Some(g) = module.funcs.get(callee) else { return fault("call through a bad pointer") };
                            if depth >= FRAME_LIMIT {
                                return fault("recursion is too deep");
                            }
                            #[cfg(feature = "hypo")]
                            if self.ahead.is_some() && regs.len() * 8 + depth * 256 > AHEAD_STACK {
                                return self.reached("it calls itself too deeply");
                            }
                            // A call takes about as long as five other steps; the end of the block counts one of them.
                            #[cfg(feature = "hypo")]
                            if let Some(ahead) = &mut self.ahead {
                                ahead.steps = ahead.steps.saturating_sub(4);
                            }
                            let new_base = regs.len();
                            regs.resize(new_base + (g.nvregs as usize).max(args.len()), 0);
                            for (i, a) in args.iter().enumerate() {
                                regs[new_base + i] = get!(*a);
                            }
                            let dst = dst.map(|d| base + d as usize);
                            frames.push(Frame { func: callee, block: 0, ip: 0, base: new_base, dst });
                            continue 'frames;
                        }
                        Inst::CallExt(dst, x, ref args) => {
                            let import = &module.imports[x];
                            if import.lib != "vm" {
                                return Err(Stop::Fault(format!(
                                    "'{}' is only available in compiled programs",
                                    import.symbol
                                )));
                            }
                            let vals: Vec<i64> = args.iter().map(|a| get!(*a)).collect();
                            let r = self.system(&import.symbol, &vals)?;
                            if let Some(d) = dst {
                                set!(d, r);
                            }
                        }
                        Inst::Protect(..) | Inst::Escape(..) => {
                            return fault("Python modules cannot be interpreted");
                        }
                        Inst::Syscall(..) | Inst::Clone(..) => {
                            return fault("syscall! only works in compiled Linux programs");
                        }
                    }
                }
                #[cfg(feature = "hypo")]
                if let Some(ahead) = &mut self.ahead {
                    match ahead.steps.checked_sub(block.insts.len() as u64 + 1) {
                        Some(left) => ahead.steps = left,
                        None => return self.reached("it takes more than 3 billion steps"),
                    }
                }
                match block.term {
                    Term::Jmp(t) => frame.block = t,
                    Term::Br(c, a, b) => frame.block = if get!(c) != 0 { a } else { b },
                    Term::Switch(v, ref cases, other) => {
                        let v = get!(v);
                        frame.block = cases.binary_search_by_key(&v, |c| c.0).map_or(other, |i| cases[i].1);
                    }
                    Term::Ret(v) => {
                        let v = get!(v);
                        let done = frames.pop().unwrap();
                        regs.truncate(done.base);
                        if frames.is_empty() {
                            return Ok(v);
                        }
                        if let Some(d) = done.dst {
                            regs[d] = v;
                        }
                        continue 'frames;
                    }
                    Term::Trap => return fault("reached code that cannot run"),
                }
                frame.ip = 0;
            }
        }
    }
}
