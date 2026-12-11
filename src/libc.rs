//! What a translated program may hand straight to the real C library. A function belongs here
//! only if every argument and its result are whole numbers or pointers, and it never calls back
//! into the program. Names are as in C.

/// A fixed number of arguments, so they are all in registers.
pub const PLAIN: &str = "
    __assert_rtn __bzero __chk_fail __error __maskrune __memcpy_chk __memmove_chk __memset_chk
    ___mb_cur_max __srget __stack_chk_fail __stpcpy_chk __strcat_chk __strcpy_chk __strlcat_chk __strlcpy_chk
    __strncat_chk __strncpy_chk __swbuf __tolower __toupper
    _exit abort abs access alarm arc4random arc4random_buf arc4random_uniform asctime atoi atol atoll
    basename bzero calloc chdir chflags chmod chown clearerr clock_gettime close closedir ctime
    dirfd dirname dup dup2
    exit fchdir fchmod fchown fclose fdopen feof ferror fflush fgetc fgetln fgetpos fgets fileno
    fopen fork fpurge fputc fputs fread free freopen fseek fseeko fsetpos fstat fstatat fstatfs fsync
    ftell ftello ftruncate futimes fwrite
    getc getchar getcwd getdelim getegid getenv geteuid getgid getgrgid getgrnam getgroups
    gethostname getline getlogin getopt getopt_long getpagesize getpgrp getpid getppid getpwnam
    getpwuid getrlimit getrusage getsubopt gettimeofday getuid getwd gmtime gmtime_r
    isatty isalnum isalpha isdigit islower isprint ispunct isspace isupper iswalpha iswprint
    iswspace isxdigit
    kill labs lchmod lchown link llabs localeconv localtime localtime_r lseek lstat
    malloc mblen mbrtowc mbstowcs mbtowc memccpy memchr memcmp memcpy memmem memmove memset
    memset_pattern16 memset_pattern4 memset_pattern8 mkdir mkdtemp mkfifo mknod mkstemp mktemp
    mktime mmap mprotect munmap
    nanosleep nl_langinfo
    opendir
    pclose perror pipe popen putc putchar putenv puts
    raise rand random read readdir readlink realloc reallocf realpath remove rename rewind
    rewinddir rmdir
    setegid setenv seteuid setgid setlocale setpgid setrlimit setsid setuid setvbuf setbuf sleep
    srand srandom stat statfs stpcpy stpncpy strcasecmp strcasestr strcat strchr strcmp strcoll
    strcpy strcspn strdup strerror strftime strlcat strlcpy strlen strncasecmp strncat strncmp
    strncpy strndup strnlen strnstr strpbrk strptime strrchr strsep strsignal strspn strstr strtok
    strtok_r strtoimax strtol strtoll strtoul strtoull strtoumax strxfrm symlink sync sysconf sysctl
    sysctlbyname system
    time timegm tmpfile tolower toupper towlower towupper truncate ttyname tzset
    umask uname ungetc unlink unsetenv usleep utime utimes
    valloc vasprintf vdprintf verr verrx vfprintf vfscanf vprintf vscanf vsnprintf vsprintf
    vsscanf vsyslog vwarn vwarnx
    wait wait3 wait4 waitpid wcrtomb wcslen wcstombs wctomb wcwidth write
    accept bind compat_mode connect freeaddrinfo gai_strerror getaddrinfo listen recv recvfrom send
    sendto setsockopt shutdown socket
    acl_free acl_get_entry acl_get_flag_np acl_get_flagset_np acl_get_link_np acl_get_perm_np
    acl_get_permset acl_get_qualifier acl_get_tag_type fflagstostr fts_children fts_close fts_read
    fts_set getbsize getxattr group_from_gid humanize_number listxattr mbr_identifier_translate
    removexattr setxattr strmode strtonum user_from_uid uuid_generate uuid_unparse
    uuid_unparse_upper
    fputwc getwchar mbrlen putwchar
    malloc_type_calloc malloc_type_malloc malloc_type_realloc
    xo_close_container xo_close_instance xo_close_list xo_finish xo_flush xo_open_container
    xo_create_to_file xo_destroy xo_open_instance xo_open_list xo_parse_args xo_set_flags
";

/// Further arguments go on the stack, where the whole of its top is passed along.
pub const VARIADIC: &str = "
    __snprintf_chk __sprintf_chk asprintf dprintf err errc errx execl execle execlp fcntl fprintf
    fscanf ioctl open openat printf scanf snprintf sprintf sscanf syslog warn warnc warnx
    xo_emit xo_emit_h xo_err xo_errx xo_warn xo_warnx
";

/// Variables the library owns. The program's pointer to each is looked up when it starts.
pub const DATA: &str = "
    _DefaultRuneLocale __mb_cur_max __stack_chk_guard __stderrp __stdinp __stdoutp daylight
    environ mach_task_self_ optarg opterr optind optopt optreset sys_errlist sys_nerr
    sys_siglist sys_signame timezone tzname vm_page_size
";

pub fn lists(table: &str, name: &str) -> bool {
    table.split_ascii_whitespace().any(|n| n == name)
}
