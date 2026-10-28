#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include "../../core/include/acord.h"


#ifndef ACORD_VIEWPORT_H
#define ACORD_VIEWPORT_H

#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

#define PANEL_PAD 10.0

#define GAP 8.0

#define PAD 180.0

#define BAR 16.0

#define PAREN (1 << 0)

#define BRACKET (1 << 1)

#define BRACE (1 << 2)

#define SINGLE (1 << 3)

#define DOUBLE (1 << 4)

#define BACKTICK (1 << 5)

#define ALL (((((PAREN | BRACKET) | BRACE) | SINGLE) | DOUBLE) | BACKTICK)

#define HEIGHT 20.0

#define BASE_BOOST 0.30

#define THRESHOLD_PX 6.0

#define EVAL_RESULT_KIND 24

#define EVAL_ERROR_KIND 25

#define USER_IDENT_PALETTE_SIZE 8

#define USER_IDENT_HOP 3

#define PADDING 8.0

#define Spacing_DEFAULT_SIZE 14.0

/**
 * wgpu surface, iced renderer, and state for one browser window.
 */
typedef struct BrowserHandle BrowserHandle;

typedef struct TextPos TextPos;

typedef struct ViewportHandle ViewportHandle;



struct ViewportHandle *viewport_create(void *nsview, float width, float height, float scale);

void viewport_destroy(struct ViewportHandle *handle);

void viewport_render(struct ViewportHandle *handle);

void viewport_resize(struct ViewportHandle *handle, float width, float height, float scale);

void viewport_mouse_event(struct ViewportHandle *handle,
                          float x,
                          float y,
                          uint8_t button,
                          bool pressed);

void viewport_key_event(struct ViewportHandle *handle,
                        uint32_t key,
                        uint32_t modifiers,
                        bool pressed,
                        const char *text);

void viewport_scroll_event(struct ViewportHandle *handle,
                           float x,
                           float y,
                           float delta_x,
                           float delta_y);

void viewport_set_text(struct ViewportHandle *handle, const char *text);

void viewport_open_conflict(struct ViewportHandle *handle,
                            const char *base,
                            const char *acord,
                            const char *disk);

void viewport_settle_conflict(struct ViewportHandle *handle, const char *refused);

bool viewport_has_conflict(struct ViewportHandle *handle);

void viewport_set_lang(struct ViewportHandle *handle, const char *ext);

char *viewport_get_text(struct ViewportHandle *handle);

void viewport_free_string(char *s);

/**
 * returns the archive zip bytes or null; writes the length to len_out.
 */
uint8_t *viewport_take_sidecar_bytes(struct ViewportHandle *handle, uintptr_t *len_out);

/**
 * applies archive zip bytes back into the document.
 */
void viewport_apply_sidecar_bytes(struct ViewportHandle *handle,
                                  const uint8_t *bytes,
                                  uintptr_t len);

/**
 * frees byte buffers returned by viewport_take_sidecar_bytes.
 */
uint8_t *viewport_bundled_font(uintptr_t index, uintptr_t *len_out);

void viewport_free_bytes(uint8_t *ptr, uintptr_t len);

/**
 * renders the document to PDF bytes; free with viewport_free_bytes.
 */
uint8_t *viewport_render_pdf(struct ViewportHandle *handle, const char *title, uintptr_t *out_len);

void viewport_set_theme(struct ViewportHandle *handle, const char *name);

void viewport_set_line_indicator(struct ViewportHandle *handle, const char *mode);

void viewport_set_gutter_rainbow(struct ViewportHandle *handle, bool enabled);

void viewport_set_auto_pair_flags(struct ViewportHandle *handle, uint32_t flags);

uint32_t viewport_get_auto_pair_flags(void);

void viewport_send_command(struct ViewportHandle *handle, uint32_t command);

void viewport_set_settings_view(struct ViewportHandle *handle,
                                const char *theme_mode,
                                const char *line_indicator,
                                bool gutter_rainbow,
                                const char *auto_save_dir,
                                const char *unsaved_on_quit);

void viewport_set_review(struct ViewportHandle *handle,
                         uintptr_t position,
                         uintptr_t count,
                         bool saved);

char *viewport_take_shell_action(struct ViewportHandle *handle);

struct BrowserHandle *browser_create(void *nsview,
                                     float width,
                                     float height,
                                     float scale,
                                     const char *notes_dir);

void browser_destroy(struct BrowserHandle *handle);

void browser_render(struct BrowserHandle *handle);

void browser_resize(struct BrowserHandle *handle, float width, float height, float scale);

void browser_mouse_event(struct BrowserHandle *handle,
                         float x,
                         float y,
                         uint8_t button,
                         bool pressed);

void browser_scroll_event(struct BrowserHandle *handle, float delta_x, float delta_y);

void browser_key_event(struct BrowserHandle *handle,
                       uint32_t key,
                       uint32_t modifiers,
                       bool pressed,
                       const char *text);

char *browser_take_pending_open(struct BrowserHandle *handle);

/**
 * count of staged clipboard writes awaiting the shell.
 */
uint32_t browser_pending_copy_count(struct BrowserHandle *handle);

/**
 * returns the staged clipboard write at the index, or null when out of range.
 */
char *browser_pending_copy_item(struct BrowserHandle *handle, uint32_t index);

/**
 * drops the staged clipboard writes once the shell has read them.
 */
void browser_clear_pending_copy(struct BrowserHandle *handle);

void browser_refresh(struct BrowserHandle *handle);

/**
 * dispatches a zoom command into the browser scale state.
 */
void browser_send_command(struct BrowserHandle *handle, uint32_t command);

uint32_t browser_moved_count(struct BrowserHandle *handle);

char *browser_moved_item(struct BrowserHandle *handle, uint32_t index, bool destination);

void browser_clear_moved(struct BrowserHandle *handle);

char *browser_followed_path(const char *path, const char *from, const char *to);

uint32_t viewport_render_mode(struct ViewportHandle *handle);

/**
 * returns 0 for free, 1 for relative, 2 for anchored layout mode.
 */
uint32_t viewport_layout_mode(struct ViewportHandle *handle);

/**
 * returns true when 0.25-line snapping is on for drags and resizes.
 */
bool viewport_snapping(struct ViewportHandle *handle);

#endif  /* ACORD_VIEWPORT_H */
