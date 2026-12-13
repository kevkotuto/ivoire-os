#include "jerryscript.h"
#include <string.h>
extern _Noreturn void js_stop(int);
extern void js_write(const void *,size_t,int);

size_t strlen(const char *s) {size_t n=0;while(s[n]) n++;return n;}
int strcmp(const char *a,const char *b) {
    while (*a && *a==*b) {a++;b++;}
    return (unsigned char)*a-(unsigned char)*b;
}
void jerry_port_init(void) {}
void jerry_port_fatal(jerry_fatal_code_t code) {js_stop(128+(int)code);}
void jerry_port_log(const char *s) {js_write(s,strlen(s),1);}
int32_t jerry_port_local_tza(double ms) {return 0;}
double jerry_port_current_time(void) {return __builtin_nan("");}

static jerry_value_t halt(void *counter) {
    if (++*(unsigned *)counter >= 1024) js_stop(124);
    return jerry_undefined();
}
int evaluate(const unsigned char *source,size_t n,const unsigned char *bootstrap,size_t size_js) {
    unsigned count=0;
    jerry_init(JERRY_INIT_EMPTY);
    jerry_halt_handler(100,halt,&count);
    if (size_js) {
        // Supply the document as data. Never concatenate markup into JavaScript.
        jerry_value_t global=jerry_current_realm();
        jerry_value_t html=jerry_string(source,n,JERRY_ENCODING_UTF8);
        jerry_value_t ok=jerry_object_set_sz(global,"__source",html);
        if (!jerry_value_is_true(ok)) js_stop(1);
        jerry_value_free(ok);
        jerry_value_free(html);
        jerry_value_free(global);
        source=bootstrap;
        n=size_js;
    }
    jerry_value_t result=jerry_eval(source,n,0);
    bool error=jerry_value_is_exception(result);
    if(error) result=jerry_exception_value(result,true);
    jerry_value_t text=jerry_value_to_string(result);
    static unsigned char out[4097];
    if(jerry_value_is_exception(text)) js_stop(1);
    // JerryScript 3.0.0 converts the entire UTF-8 string but casts the
    // non-ASCII conversion count to uint8_t. Use the preflight byte length.
    size_t size=jerry_string_size(text,JERRY_ENCODING_UTF8);
    if(size>=sizeof out) js_stop(1);
    jerry_string_to_buffer(text,JERRY_ENCODING_UTF8,out,sizeof out-1);
    out[size++]='\n';
    js_write(out,size,error);
    // One document per process. Returning calls iv::exit immediately and reclaims
    // the entire private heap, including cycles retained by class prototypes.
    return error ? 1 : 0;
}
