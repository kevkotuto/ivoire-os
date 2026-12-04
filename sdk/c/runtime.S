.text
.p2align 2
.global ivos_abi_version
ivos_abi_version:
    mov x8, #5
    svc #0
    ret

.global ivos_write
ivos_write:
    mov x8, #4
    svc #0
    ret

.global ivos_exit
ivos_exit:
    mov x8, #0
    svc #0
    brk #0

.global ivos_ivlib_symbol
ivos_ivlib_symbol:
    mov x8, #37
    svc #0
    ret

.global ivos_tcp_socket
ivos_tcp_socket:
    mov x1, #1
    mov x8, #24
    svc #0
    ret

.global ivos_connect6
ivos_connect6:
    and x2, x2, #0xffff
    mov x8, #38
    svc #0
    ret

.global ivos_read
ivos_read:
    mov x8, #14
    svc #0
    ret
