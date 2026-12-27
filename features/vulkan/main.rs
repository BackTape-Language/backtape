//! `bt-feature-vulkan`: runs a `gpu each` kernel on a Vulkan GPU. A compiled program (or `bt`) starts it and
//! talks to it over its standard input and output; any failure sends the caller back to the CPU.
//!
//!     bt-feature-vulkan probe     exit 0 and print "ok" when a GPU with 64-bit integers is usable, else 1
//!     bt-feature-vulkan           serve one request from stdin
//!
//! Request (little-endian): u32 kernel length, the kernel (`BTK1`, see `src/kernel.rs`), u64 n, u64 input
//! length, the captured ints (as many as the kernel says), then the input ints. Reply: one status byte (0 ok,
//! 1 no usable Vulkan or no `shaderInt64`, 2 the run failed), then for 0 the n results as i64.
//!
//! This is the only program in the project that uses `unsafe`: Vulkan is a C library loaded at run time, so
//! the program stays one static file and works (as "no GPU") where Vulkan is not installed.

#![allow(unsafe_op_in_unsafe_fn)]

#[path = "../../src/kernel.rs"]
#[allow(dead_code)]
mod kernel;
#[path = "../../src/spirv.rs"]
#[allow(dead_code)]
mod spirv;

use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{Read, Write};
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

#[cfg(unix)]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: i32) -> Handle;
    fn dlsym(handle: Handle, name: *const c_char) -> Handle;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryA(path: *const c_char) -> Handle;
    fn GetProcAddress(handle: Handle, name: *const c_char) -> Handle;
}

unsafe fn open_library(path: &str) -> Handle {
    let Ok(path) = CString::new(path) else { return null_mut() };
    #[cfg(unix)]
    {
        dlopen(path.as_ptr(), 2)
    }
    #[cfg(windows)]
    {
        LoadLibraryA(path.as_ptr())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        null_mut()
    }
}

unsafe fn symbol(library: Handle, name: &str) -> Handle {
    let Ok(name) = CString::new(name) else { return null_mut() };
    #[cfg(unix)]
    {
        dlsym(library, name.as_ptr())
    }
    #[cfg(windows)]
    {
        GetProcAddress(library, name.as_ptr())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (library, name);
        null_mut()
    }
}

/// Where the Vulkan loader may be. `BT_VULKAN_LIB` comes first, for tests and unusual installs.
fn library_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::var("BT_VULKAN_LIB").into_iter().collect();
    let all: &[&str] = if cfg!(windows) {
        &["vulkan-1.dll"]
    } else if cfg!(target_os = "macos") {
        &["libvulkan.1.dylib", "libvulkan.dylib", "/opt/homebrew/lib/libvulkan.dylib", "/usr/local/lib/libvulkan.dylib"]
    } else {
        &["libvulkan.so.1", "libvulkan.so"]
    };
    names.extend(all.iter().map(|s| s.to_string()));
    names
}

// The parts of Vulkan this program uses, laid out as the C headers do. Every handle that is not a pointer is a
// 64-bit number on the targets this builds for.

#[repr(C)]
struct ApplicationInfo {
    s_type: u32,
    next: *const c_void,
    name: *const c_char,
    version: u32,
    engine: *const c_char,
    engine_version: u32,
    api_version: u32,
}
#[repr(C)]
struct InstanceCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    app: *const ApplicationInfo,
    layer_count: u32,
    layers: *const *const c_char,
    ext_count: u32,
    exts: *const *const c_char,
}
#[repr(C)]
struct QueueCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    family: u32,
    count: u32,
    priorities: *const f32,
}
#[repr(C)]
struct DeviceCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    queue_count: u32,
    queues: *const QueueCreateInfo,
    layer_count: u32,
    layers: *const *const c_char,
    ext_count: u32,
    exts: *const *const c_char,
    features: *const [u32; 55],
}
#[repr(C)]
#[derive(Clone, Copy)]
struct QueueFamily {
    flags: u32,
    count: u32,
    timestamp_bits: u32,
    granularity: [u32; 3],
}
#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryType {
    flags: u32,
    heap: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryHeap {
    size: u64,
    flags: u32,
}
#[repr(C)]
struct MemoryProperties {
    type_count: u32,
    types: [MemoryType; 32],
    heap_count: u32,
    heaps: [MemoryHeap; 16],
}
#[repr(C)]
struct ExtensionProperties {
    name: [c_char; 256],
    spec: u32,
}
#[repr(C)]
struct BufferCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    size: u64,
    usage: u32,
    sharing: u32,
    family_count: u32,
    families: *const u32,
}
#[repr(C)]
struct MemoryRequirements {
    size: u64,
    alignment: u64,
    type_bits: u32,
}
#[repr(C)]
struct MemoryAllocateInfo {
    s_type: u32,
    next: *const c_void,
    size: u64,
    type_index: u32,
}
#[repr(C)]
struct ShaderModuleCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    code_size: usize,
    code: *const u32,
}
#[repr(C)]
struct LayoutBinding {
    binding: u32,
    kind: u32,
    count: u32,
    stages: u32,
    samplers: *const c_void,
}
#[repr(C)]
struct SetLayoutCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    count: u32,
    bindings: *const LayoutBinding,
}
#[repr(C)]
struct PipelineLayoutCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    set_count: u32,
    sets: *const u64,
    push_count: u32,
    pushes: *const c_void,
}
#[repr(C)]
struct StageCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    stage: u32,
    module: u64,
    name: *const c_char,
    specialization: *const c_void,
}
#[repr(C)]
struct ComputePipelineCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    stage: StageCreateInfo,
    layout: u64,
    base: u64,
    base_index: i32,
}
#[repr(C)]
struct PoolSize {
    kind: u32,
    count: u32,
}
#[repr(C)]
struct PoolCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    max_sets: u32,
    size_count: u32,
    sizes: *const PoolSize,
}
#[repr(C)]
struct SetAllocateInfo {
    s_type: u32,
    next: *const c_void,
    pool: u64,
    count: u32,
    layouts: *const u64,
}
#[repr(C)]
struct BufferInfo {
    buffer: u64,
    offset: u64,
    range: u64,
}
#[repr(C)]
struct WriteSet {
    s_type: u32,
    next: *const c_void,
    set: u64,
    binding: u32,
    element: u32,
    count: u32,
    kind: u32,
    images: *const c_void,
    buffers: *const BufferInfo,
    texels: *const c_void,
}
#[repr(C)]
struct CommandPoolCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    family: u32,
}
#[repr(C)]
struct CommandBufferAllocateInfo {
    s_type: u32,
    next: *const c_void,
    pool: u64,
    level: u32,
    count: u32,
}
#[repr(C)]
struct CommandBufferBeginInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    inheritance: *const c_void,
}
#[repr(C)]
struct SubmitInfo {
    s_type: u32,
    next: *const c_void,
    wait_count: u32,
    waits: *const u64,
    wait_stages: *const u32,
    buffer_count: u32,
    buffers: *const Handle,
    signal_count: u32,
    signals: *const u64,
}

#[repr(C)]
struct MemoryBarrier {
    s_type: u32,
    next: *const c_void,
    from: u32,
    to: u32,
}

type Alloc = *const c_void;
type Get = unsafe extern "system" fn(Handle, *const c_char) -> Handle;

/// Reads a function out of the loader as the type `T` (always a function pointer here).
unsafe fn load<T: Copy>(get: Get, owner: Handle, name: &str) -> Result<T, String> {
    let c = CString::new(name).map_err(|_| "bad name".to_string())?;
    let p = get(owner, c.as_ptr());
    if p.is_null() {
        return Err(format!("Vulkan has no {name}"));
    }
    Ok(std::mem::transmute_copy::<Handle, T>(&p))
}

fn ok(code: i32, what: &str) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(format!("{what} failed with code {code}")) }
}

struct Gpu {
    device: Handle,
    queue: Handle,
    family: u32,
    memory_types: Vec<MemoryType>,
    create_buffer: unsafe extern "system" fn(Handle, *const BufferCreateInfo, Alloc, *mut u64) -> i32,
    buffer_requirements: unsafe extern "system" fn(Handle, u64, *mut MemoryRequirements),
    allocate_memory: unsafe extern "system" fn(Handle, *const MemoryAllocateInfo, Alloc, *mut u64) -> i32,
    bind_memory: unsafe extern "system" fn(Handle, u64, u64, u64) -> i32,
    map_memory: unsafe extern "system" fn(Handle, u64, u64, u64, u32, *mut *mut c_void) -> i32,
    unmap_memory: unsafe extern "system" fn(Handle, u64),
    create_shader: unsafe extern "system" fn(Handle, *const ShaderModuleCreateInfo, Alloc, *mut u64) -> i32,
    create_set_layout: unsafe extern "system" fn(Handle, *const SetLayoutCreateInfo, Alloc, *mut u64) -> i32,
    create_pipeline_layout: unsafe extern "system" fn(Handle, *const PipelineLayoutCreateInfo, Alloc, *mut u64) -> i32,
    create_pipelines: unsafe extern "system" fn(Handle, u64, u32, *const ComputePipelineCreateInfo, Alloc, *mut u64) -> i32,
    create_pool: unsafe extern "system" fn(Handle, *const PoolCreateInfo, Alloc, *mut u64) -> i32,
    allocate_sets: unsafe extern "system" fn(Handle, *const SetAllocateInfo, *mut u64) -> i32,
    update_sets: unsafe extern "system" fn(Handle, u32, *const WriteSet, u32, *const c_void),
    create_command_pool: unsafe extern "system" fn(Handle, *const CommandPoolCreateInfo, Alloc, *mut u64) -> i32,
    allocate_commands: unsafe extern "system" fn(Handle, *const CommandBufferAllocateInfo, *mut Handle) -> i32,
    begin: unsafe extern "system" fn(Handle, *const CommandBufferBeginInfo) -> i32,
    bind_pipeline: unsafe extern "system" fn(Handle, u32, u64),
    bind_sets: unsafe extern "system" fn(Handle, u32, u64, u32, u32, *const u64, u32, *const u32),
    dispatch: unsafe extern "system" fn(Handle, u32, u32, u32),
    barrier: unsafe extern "system" fn(Handle, u32, u32, u32, u32, *const MemoryBarrier, u32, *const c_void, u32, *const c_void),
    end: unsafe extern "system" fn(Handle) -> i32,
    submit: unsafe extern "system" fn(Handle, u32, *const SubmitInfo, u64) -> i32,
    wait_idle: unsafe extern "system" fn(Handle) -> i32,
}

unsafe fn has_extension(list: &[ExtensionProperties], name: &str) -> bool {
    list.iter().any(|e| CStr::from_ptr(e.name.as_ptr()).to_bytes() == name.as_bytes())
}

/// Opens Vulkan, picks the first GPU with 64-bit integers and a compute queue, and makes a device. The loader
/// and the instance are never closed: the program does one job and exits.
unsafe fn start() -> Result<Gpu, String> {
    let library = library_names().iter().map(|n| open_library(n)).find(|h| !h.is_null()).ok_or("the Vulkan library is not installed")?;
    // Checked before it becomes a function pointer: Rust assumes that one of those is never null.
    let entry = symbol(library, "vkGetInstanceProcAddr");
    if entry.is_null() {
        return Err("the Vulkan library has no vkGetInstanceProcAddr".into());
    }
    let get: Get = std::mem::transmute_copy::<Handle, Get>(&entry);

    let create_instance: unsafe extern "system" fn(*const InstanceCreateInfo, Alloc, *mut Handle) -> i32 = load(get, null_mut(), "vkCreateInstance")?;
    let instance_extensions: unsafe extern "system" fn(*const c_char, *mut u32, *mut ExtensionProperties) -> i32 =
        load(get, null_mut(), "vkEnumerateInstanceExtensionProperties")?;
    let mut n = 0u32;
    ok(instance_extensions(null(), &mut n, null_mut()), "listing the Vulkan extensions")?;
    let mut have: Vec<ExtensionProperties> = (0..n).map(|_| std::mem::zeroed()).collect();
    ok(instance_extensions(null(), &mut n, have.as_mut_ptr()), "listing the Vulkan extensions")?;
    have.truncate(n as usize);

    // MoltenVK (Vulkan on a Mac) is only listed when asked for by name.
    let portability = CString::new("VK_KHR_portability_enumeration").unwrap();
    let wanted = [portability.as_ptr()];
    let portable = has_extension(&have, "VK_KHR_portability_enumeration");
    let app = ApplicationInfo { s_type: 0, next: null(), name: null(), version: 0, engine: null(), engine_version: 0, api_version: 0x0040_1000 };
    let info = InstanceCreateInfo {
        s_type: 1,
        next: null(),
        flags: if portable { 1 } else { 0 },
        app: &app,
        layer_count: 0,
        layers: null(),
        ext_count: portable as u32,
        exts: wanted.as_ptr(),
    };
    let mut instance: Handle = null_mut();
    ok(create_instance(&info, null(), &mut instance), "creating a Vulkan instance")?;

    let enumerate: unsafe extern "system" fn(Handle, *mut u32, *mut Handle) -> i32 = load(get, instance, "vkEnumeratePhysicalDevices")?;
    let features_of: unsafe extern "system" fn(Handle, *mut [u32; 55]) = load(get, instance, "vkGetPhysicalDeviceFeatures")?;
    let families_of: unsafe extern "system" fn(Handle, *mut u32, *mut QueueFamily) = load(get, instance, "vkGetPhysicalDeviceQueueFamilyProperties")?;
    let memory_of: unsafe extern "system" fn(Handle, *mut MemoryProperties) = load(get, instance, "vkGetPhysicalDeviceMemoryProperties")?;
    let device_extensions: unsafe extern "system" fn(Handle, *const c_char, *mut u32, *mut ExtensionProperties) -> i32 =
        load(get, instance, "vkEnumerateDeviceExtensionProperties")?;
    let create_device: unsafe extern "system" fn(Handle, *const DeviceCreateInfo, Alloc, *mut Handle) -> i32 = load(get, instance, "vkCreateDevice")?;
    let device_proc: Get = load(get, instance, "vkGetDeviceProcAddr")?;

    let mut count = 0u32;
    ok(enumerate(instance, &mut count, null_mut()), "listing the GPUs")?;
    if count == 0 {
        return Err("Vulkan finds no GPU".into());
    }
    let mut gpus: Vec<Handle> = vec![null_mut(); count as usize];
    ok(enumerate(instance, &mut count, gpus.as_mut_ptr()), "listing the GPUs")?;
    gpus.truncate(count as usize);

    for gpu in gpus {
        let mut features = [0u32; 55];
        features_of(gpu, &mut features);
        // shaderInt64 is the 41st feature: a BackTape int is 64 bits wide.
        if features[40] == 0 {
            continue;
        }
        let mut n = 0u32;
        families_of(gpu, &mut n, null_mut());
        let mut families = vec![QueueFamily { flags: 0, count: 0, timestamp_bits: 0, granularity: [0; 3] }; n as usize];
        families_of(gpu, &mut n, families.as_mut_ptr());
        let Some(family) = families.iter().position(|f| f.flags & 2 != 0 && f.count > 0) else { continue };

        let mut n = 0u32;
        ok(device_extensions(gpu, null(), &mut n, null_mut()), "listing the device extensions")?;
        let mut have: Vec<ExtensionProperties> = (0..n).map(|_| std::mem::zeroed()).collect();
        ok(device_extensions(gpu, null(), &mut n, have.as_mut_ptr()), "listing the device extensions")?;
        have.truncate(n as usize);
        let subset = CString::new("VK_KHR_portability_subset").unwrap();
        let wanted = [subset.as_ptr()];
        let needs_subset = has_extension(&have, "VK_KHR_portability_subset");

        let mut enabled = [0u32; 55];
        enabled[40] = 1;
        let priority = 1.0f32;
        let queue_info = QueueCreateInfo { s_type: 2, next: null(), flags: 0, family: family as u32, count: 1, priorities: &priority };
        let info = DeviceCreateInfo {
            s_type: 3,
            next: null(),
            flags: 0,
            queue_count: 1,
            queues: &queue_info,
            layer_count: 0,
            layers: null(),
            ext_count: needs_subset as u32,
            exts: wanted.as_ptr(),
            features: &enabled,
        };
        let mut device: Handle = null_mut();
        if create_device(gpu, &info, null(), &mut device) != 0 {
            continue;
        }

        let mut memory: MemoryProperties = std::mem::zeroed();
        memory_of(gpu, &mut memory);
        let memory_types = memory.types[..memory.type_count as usize].to_vec();
        let get_queue: unsafe extern "system" fn(Handle, u32, u32, *mut Handle) = load(device_proc, device, "vkGetDeviceQueue")?;
        let mut queue: Handle = null_mut();
        get_queue(device, family as u32, 0, &mut queue);
        return Ok(Gpu {
            device,
            queue,
            family: family as u32,
            memory_types,
            create_buffer: load(device_proc, device, "vkCreateBuffer")?,
            buffer_requirements: load(device_proc, device, "vkGetBufferMemoryRequirements")?,
            allocate_memory: load(device_proc, device, "vkAllocateMemory")?,
            bind_memory: load(device_proc, device, "vkBindBufferMemory")?,
            map_memory: load(device_proc, device, "vkMapMemory")?,
            unmap_memory: load(device_proc, device, "vkUnmapMemory")?,
            create_shader: load(device_proc, device, "vkCreateShaderModule")?,
            create_set_layout: load(device_proc, device, "vkCreateDescriptorSetLayout")?,
            create_pipeline_layout: load(device_proc, device, "vkCreatePipelineLayout")?,
            create_pipelines: load(device_proc, device, "vkCreateComputePipelines")?,
            create_pool: load(device_proc, device, "vkCreateDescriptorPool")?,
            allocate_sets: load(device_proc, device, "vkAllocateDescriptorSets")?,
            update_sets: load(device_proc, device, "vkUpdateDescriptorSets")?,
            create_command_pool: load(device_proc, device, "vkCreateCommandPool")?,
            allocate_commands: load(device_proc, device, "vkAllocateCommandBuffers")?,
            begin: load(device_proc, device, "vkBeginCommandBuffer")?,
            bind_pipeline: load(device_proc, device, "vkCmdBindPipeline")?,
            bind_sets: load(device_proc, device, "vkCmdBindDescriptorSets")?,
            dispatch: load(device_proc, device, "vkCmdDispatch")?,
            barrier: load(device_proc, device, "vkCmdPipelineBarrier")?,
            end: load(device_proc, device, "vkEndCommandBuffer")?,
            submit: load(device_proc, device, "vkQueueSubmit")?,
            wait_idle: load(device_proc, device, "vkQueueWaitIdle")?,
        });
    }
    Err("no GPU here has 64-bit integers (shaderInt64) and a compute queue".into())
}

/// The smallest sizes every Vulkan device must support: 65535 groups of 64, and a 128 MiB storage buffer.
const MOST_ITEMS: u64 = 65535 * 64;
const MOST_BYTES: u64 = 128 << 20;

struct Buffer {
    handle: u64,
    memory: u64,
}

impl Gpu {
    /// A buffer the CPU and GPU both see (host visible and coherent), holding `bytes` at least 8 bytes long.
    unsafe fn buffer(&self, bytes: u64) -> Result<Buffer, String> {
        let bytes = bytes.max(8);
        let info = BufferCreateInfo { s_type: 12, next: null(), flags: 0, size: bytes, usage: 0x20, sharing: 0, family_count: 0, families: null() };
        let mut handle = 0u64;
        ok((self.create_buffer)(self.device, &info, null(), &mut handle), "creating a buffer")?;
        let mut need = MemoryRequirements { size: 0, alignment: 0, type_bits: 0 };
        (self.buffer_requirements)(self.device, handle, &mut need);
        let index = self
            .memory_types
            .iter()
            .enumerate()
            .position(|(i, t)| need.type_bits & (1 << i) != 0 && t.flags & 6 == 6)
            .ok_or("no memory both the CPU and the GPU can see")?;
        let alloc = MemoryAllocateInfo { s_type: 5, next: null(), size: need.size, type_index: index as u32 };
        let mut memory = 0u64;
        ok((self.allocate_memory)(self.device, &alloc, null(), &mut memory), "allocating GPU memory")?;
        ok((self.bind_memory)(self.device, handle, memory, 0), "binding GPU memory")?;
        Ok(Buffer { handle, memory })
    }

    unsafe fn fill(&self, b: &Buffer, values: &[i64]) -> Result<(), String> {
        let mut at: *mut c_void = null_mut();
        ok((self.map_memory)(self.device, b.memory, 0, u64::MAX, 0, &mut at), "mapping GPU memory")?;
        if !values.is_empty() {
            std::ptr::copy_nonoverlapping(values.as_ptr(), at as *mut i64, values.len());
        }
        (self.unmap_memory)(self.device, b.memory);
        Ok(())
    }

    unsafe fn read(&self, b: &Buffer, n: usize) -> Result<Vec<i64>, String> {
        let mut at: *mut c_void = null_mut();
        ok((self.map_memory)(self.device, b.memory, 0, u64::MAX, 0, &mut at), "mapping GPU memory")?;
        let mut out = vec![0i64; n];
        std::ptr::copy_nonoverlapping(at as *const i64, out.as_mut_ptr(), n);
        (self.unmap_memory)(self.device, b.memory);
        Ok(out)
    }

    unsafe fn run(&self, kernel: &kernel::Kernel, n: u64, input: &[i64], captured: &[i64]) -> Result<Vec<i64>, String> {
        if n == 0 {
            return Ok(Vec::new());
        }
        if n > MOST_ITEMS || n * 8 > MOST_BYTES || input.len() as u64 * 8 > MOST_BYTES {
            return Err("more items than every GPU takes in one run".into());
        }
        let module = spirv::shader(kernel)?;
        let (output, inputs, caps) = (self.buffer(n * 8)?, self.buffer(input.len() as u64 * 8)?, self.buffer(captured.len() as u64 * 8)?);
        self.fill(&inputs, input)?;
        self.fill(&caps, captured)?;

        let code = ShaderModuleCreateInfo { s_type: 16, next: null(), flags: 0, code_size: module.words.len() * 4, code: module.words.as_ptr() };
        let mut shader = 0u64;
        ok((self.create_shader)(self.device, &code, null(), &mut shader), "creating the shader")?;

        let bindings: Vec<LayoutBinding> = (0..3).map(|i| LayoutBinding { binding: i, kind: 7, count: 1, stages: 0x20, samplers: null() }).collect();
        let layout_info = SetLayoutCreateInfo { s_type: 32, next: null(), flags: 0, count: 3, bindings: bindings.as_ptr() };
        let mut set_layout = 0u64;
        ok((self.create_set_layout)(self.device, &layout_info, null(), &mut set_layout), "creating the descriptor layout")?;
        let pipe_layout_info = PipelineLayoutCreateInfo { s_type: 30, next: null(), flags: 0, set_count: 1, sets: &set_layout, push_count: 0, pushes: null() };
        let mut pipe_layout = 0u64;
        ok((self.create_pipeline_layout)(self.device, &pipe_layout_info, null(), &mut pipe_layout), "creating the pipeline layout")?;

        let entry = CString::new("main").unwrap();
        let stage = StageCreateInfo { s_type: 18, next: null(), flags: 0, stage: 0x20, module: shader, name: entry.as_ptr(), specialization: null() };
        let pipe_info = ComputePipelineCreateInfo { s_type: 29, next: null(), flags: 0, stage, layout: pipe_layout, base: 0, base_index: -1 };
        let mut pipeline = 0u64;
        ok((self.create_pipelines)(self.device, 0, 1, &pipe_info, null(), &mut pipeline), "creating the compute pipeline")?;

        let size = PoolSize { kind: 7, count: 3 };
        let pool_info = PoolCreateInfo { s_type: 33, next: null(), flags: 0, max_sets: 1, size_count: 1, sizes: &size };
        let mut pool = 0u64;
        ok((self.create_pool)(self.device, &pool_info, null(), &mut pool), "creating the descriptor pool")?;
        let alloc = SetAllocateInfo { s_type: 34, next: null(), pool, count: 1, layouts: &set_layout };
        let mut set = 0u64;
        ok((self.allocate_sets)(self.device, &alloc, &mut set), "allocating the descriptor set")?;
        let infos = [&output, &inputs, &caps].map(|b| BufferInfo { buffer: b.handle, offset: 0, range: u64::MAX });
        let writes: Vec<WriteSet> = (0..3)
            .map(|i| WriteSet { s_type: 35, next: null(), set, binding: i as u32, element: 0, count: 1, kind: 7, images: null(), buffers: &infos[i], texels: null() })
            .collect();
        (self.update_sets)(self.device, 3, writes.as_ptr(), 0, null());

        let pool_info = CommandPoolCreateInfo { s_type: 39, next: null(), flags: 0, family: self.family };
        let mut commands_pool = 0u64;
        ok((self.create_command_pool)(self.device, &pool_info, null(), &mut commands_pool), "creating the command pool")?;
        let alloc = CommandBufferAllocateInfo { s_type: 40, next: null(), pool: commands_pool, level: 0, count: 1 };
        let mut commands: Handle = null_mut();
        ok((self.allocate_commands)(self.device, &alloc, &mut commands), "allocating the command buffer")?;
        let begin = CommandBufferBeginInfo { s_type: 42, next: null(), flags: 0, inheritance: null() };
        ok((self.begin)(commands, &begin), "starting the command buffer")?;
        (self.bind_pipeline)(commands, 1, pipeline);
        (self.bind_sets)(commands, 1, pipe_layout, 0, 1, &set, 0, null());
        (self.dispatch)(commands, n.div_ceil(64) as u32, 1, 1);
        // What the shader wrote (0x40, compute stage 0x800) is made visible to the CPU (0x2000, host stage 0x4000).
        // Waiting for the queue does not promise that by itself.
        let visible = MemoryBarrier { s_type: 46, next: null(), from: 0x40, to: 0x2000 };
        (self.barrier)(commands, 0x800, 0x4000, 0, 1, &visible, 0, null(), 0, null());
        ok((self.end)(commands), "ending the command buffer")?;
        let submit = SubmitInfo {
            s_type: 4,
            next: null(),
            wait_count: 0,
            waits: null(),
            wait_stages: null(),
            buffer_count: 1,
            buffers: &commands,
            signal_count: 0,
            signals: null(),
        };
        ok((self.submit)(self.queue, 1, &submit, 0), "submitting the work")?;
        ok((self.wait_idle)(self.queue), "waiting for the GPU")?;
        self.read(&output, n as usize)
    }
}

fn take(input: &mut impl Read, bytes: usize) -> Result<Vec<u8>, String> {
    let mut v = vec![0u8; bytes];
    input.read_exact(&mut v).map_err(|e| format!("the request is cut short: {e}"))?;
    Ok(v)
}

fn numbers(input: &mut impl Read, count: usize) -> Result<Vec<i64>, String> {
    let raw = take(input, count.checked_mul(8).ok_or("the request is too large")?)?;
    Ok(raw.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap_or([0; 8]))).collect())
}

fn word(input: &mut impl Read, bytes: usize) -> Result<u64, String> {
    let raw = take(input, bytes)?;
    let mut padded = [0u8; 8];
    padded[..bytes].copy_from_slice(&raw);
    Ok(u64::from_le_bytes(padded))
}

fn serve() -> Result<(), (u8, String)> {
    let mut input = std::io::stdin().lock();
    let read = |e: String| (2, e);
    let length = word(&mut input, 4).map_err(read)? as usize;
    if length > 1 << 20 {
        return Err((2, "the kernel is too large".into()));
    }
    let kernel = kernel::Kernel::decode(&take(&mut input, length).map_err(read)?).map_err(read)?;
    let n = word(&mut input, 8).map_err(read)?;
    let input_len = word(&mut input, 8).map_err(read)?;
    if n > MOST_ITEMS || input_len > MOST_BYTES / 8 {
        return Err((2, "more items than every GPU takes in one run".into()));
    }
    let captured = numbers(&mut input, kernel.captured as usize).map_err(read)?;
    let items = numbers(&mut input, input_len as usize).map_err(read)?;
    // A range has its start as item 0, and a list needs one item for every thread.
    if (!kernel.from_list && items.is_empty()) || (kernel.from_list && (items.len() as u64) < n) {
        return Err((2, "the request has too few input values".into()));
    }
    let gpu = unsafe { start() }.map_err(|e| (1, e))?;
    let results = unsafe { gpu.run(&kernel, n, &items, &captured) }.map_err(|e| (2, e))?;
    let mut out = vec![0u8];
    out.extend(results.iter().flat_map(|v| v.to_le_bytes()));
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&out).and_then(|_| stdout.flush()).map_err(|e| (2, e.to_string()))
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("bt-feature-vulkan {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("probe") {
        match unsafe { start() } {
            Ok(_) => println!("ok"),
            Err(e) => {
                println!("no: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Err((status, why)) = serve() {
        eprintln!("bt-feature-vulkan: {why}");
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(&[status]).and_then(|_| stdout.flush());
        std::process::exit(1);
    }
}
