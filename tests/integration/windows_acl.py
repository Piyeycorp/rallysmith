"""Windows descriptor checks against disposable fixtures; no OS accounts are created."""
import ctypes as C
from ctypes import wintypes as W
from contextlib import contextmanager

P = C.c_void_p
adv = C.WinDLL("advapi32", use_last_error=True)
kernel = C.WinDLL("kernel32", use_last_error=True)
authz = C.WinDLL("authz", use_last_error=True)

def bind(dll, name, arguments, result=W.BOOL):
    f = getattr(dll, name)
    f.argtypes, f.restype = arguments, result
    return f

get_sd = bind(adv, "GetNamedSecurityInfoW", [W.LPWSTR, C.c_int, W.DWORD, P, P, P, P, C.POINTER(P)], W.DWORD)
convert = bind(adv, "ConvertStringSecurityDescriptorToSecurityDescriptorW", [W.LPCWSTR, W.DWORD, C.POINTER(P), P])
get_dacl = bind(adv, "GetSecurityDescriptorDacl", [P, C.POINTER(W.BOOL), C.POINTER(P), C.POINTER(W.BOOL)])
set_sd = bind(adv, "SetNamedSecurityInfoW", [W.LPWSTR, C.c_int, W.DWORD, P, P, P, P], W.DWORD)
sid_from_string = bind(adv, "ConvertStringSidToSidW", [W.LPCWSTR, C.POINTER(P)])
free = bind(kernel, "LocalFree", [P], P)

def checked(value):
    if not value:
        raise C.WinError(C.get_last_error())
    return value

@contextmanager
def descriptor(path):
    sd = P()
    code = get_sd(str(path), 1, 5, None, None, None, None, C.byref(sd))
    if code:
        raise C.WinError(code)
    try:
        yield sd
    finally:
        free(sd)

@contextmanager
def broad_acl(path):
    """Temporarily broaden one owned test object's DACL and restore it on exit."""
    with descriptor(path) as original:
        temporary = P()
        checked(convert("D:P(A;OICI;FA;;;WD)", 1, C.byref(temporary), None))
        def apply(sd):
            present, defaulted, dacl = W.BOOL(), W.BOOL(), P()
            checked(get_dacl(sd, C.byref(present), C.byref(dacl), C.byref(defaulted)))
            code = set_sd(str(path), 1, 4 | 0x80000000, None, None, dacl, None)
            if code:
                raise C.WinError(code)
        try:
            apply(temporary)
            yield
        finally:
            apply(original)
            free(temporary)

class Luid(C.Structure):
    _fields_ = [("low", W.DWORD), ("high", W.LONG)]
class Request(C.Structure):
    _fields_ = [("desired", W.DWORD), ("self_sid", P), ("types", P), ("type_count", W.DWORD), ("args", P)]
class Reply(C.Structure):
    _fields_ = [("count", W.DWORD), ("granted", C.POINTER(W.DWORD)), ("sacl", C.POINTER(W.DWORD)), ("error", C.POINTER(W.DWORD))]
init_rm = bind(authz, "AuthzInitializeResourceManager", [W.DWORD, P, P, P, W.LPCWSTR, C.POINTER(P)])
init_context = bind(authz, "AuthzInitializeContextFromSid", [W.DWORD, P, P, P, Luid, P, C.POINTER(P)])
access = bind(authz, "AuthzAccessCheck", [W.DWORD, P, C.POINTER(Request), P, P, P, W.DWORD, C.POINTER(Reply), P])
free_context = bind(authz, "AuthzFreeContext", [P])
free_rm = bind(authz, "AuthzFreeResourceManager", [P])

def access_for_sid(path, sid, desired=3):
    """Evaluate file read/write bits for an explicit SID without logon or group lookup."""
    sid_ptr, rm, context = P(), P(), P()
    checked(sid_from_string(sid, C.byref(sid_ptr)))
    try:
        checked(init_rm(1, None, None, None, None, C.byref(rm)))
        checked(init_context(2, sid_ptr, rm, None, Luid(), None, C.byref(context)))
        with descriptor(path) as sd:
            mask, sacl, error = W.DWORD(), W.DWORD(), W.DWORD()
            reply = Reply(1, C.pointer(mask), C.pointer(sacl), C.pointer(error))
            checked(access(0, context, C.byref(Request(desired, None, None, 0, None)), None, sd, None, 0, C.byref(reply), None))
            return mask.value, error.value
    finally:
        if context: free_context(context)
        if rm: free_rm(rm)
        free(sid_ptr)
