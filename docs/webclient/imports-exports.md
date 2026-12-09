# Full import/export list

Generated with `just wasm-info` from `version-a18da18acb61485c` (0.750.11.7502041) on 2026-12-09. Regenerate when the client version changes.

## Imports (388)

| Module | Name | Kind |
|---|---|---|
| env | `memory` | memory |
| env | `__assert_fail` | function |
| env | `_embind_register_void` | function |
| env | `_embind_register_bool` | function |
| env | `_embind_register_integer` | function |
| env | `_embind_register_bigint` | function |
| env | `_embind_register_float` | function |
| env | `_embind_register_std_string` | function |
| env | `_embind_register_std_wstring` | function |
| env | `_embind_register_emval` | function |
| env | `_embind_register_memory_view` | function |
| env | `_embind_register_function` | function |
| env | `emscripten_set_gamepadconnected_callback_on_thread` | function |
| env | `emscripten_set_gamepaddisconnected_callback_on_thread` | function |
| env | `emscripten_get_num_gamepads` | function |
| env | `emscripten_get_gamepad_status` | function |
| env | `emscripten_sample_gamepad_data` | function |
| env | `js_external_content_sharing_deliver` | function |
| env | `emscripten_console_error` | function |
| env | `js_fetch_file` | function |
| env | `emscripten_outn` | function |
| env | `emscripten_errn` | function |
| env | `emscripten_get_now` | function |
| env | `__asyncjs__rbxFutexWaitMainJspi` | function |
| env | `html_text_input_set_rect` | function |
| env | `html_text_input_set_x_alignment` | function |
| env | `html_text_input_set_line_height` | function |
| env | `html_text_input_set_font` | function |
| env | `html_text_input_set_clip_insets` | function |
| env | `html_text_input_focus` | function |
| env | `html_text_input_copy_pending_text` | function |
| env | `html_text_input_set_read_only` | function |
| env | `html_text_input_hide` | function |
| env | `html_text_input_set_selection` | function |
| env | `html_text_input_set_text` | function |
| env | `html_text_input_show` | function |
| env | `html_text_input_set_text_color` | function |
| env | `html_text_input_set_overlay` | function |
| env | `html_text_input_shift_canvas` | function |
| env | `html_text_input_blur` | function |
| env | `html_text_input_set_y_alignment` | function |
| env | `js_linking_open_url` | function |
| env | `is_mouse_sourced_event` | function |
| env | `emscripten_asm_const_int` | function |
| env | `install_raf_frame_pacing` | function |
| env | `schedule_main_loop` | function |
| env | `emscripten_exit_with_live_runtime` | function |
| env | `emscripten_asm_const_async_on_main_thread` | function |
| env | `raf_swap_count` | function |
| env | `swap_raf_frame_now` | function |
| env | `emscripten_request_pointerlock` | function |
| env | `emscripten_exit_pointerlock` | function |
| env | `raf_interval_ms` | function |
| env | `set_rafs_per_swap` | function |
| env | `mark_raf_frame_ready` | function |
| env | `emscripten_asm_const_double` | function |
| env | `preallocate_emscripten_key_event_buffer` | function |
| env | `emscripten_get_element_css_size` | function |
| env | `get_effective_device_pixel_ratio` | function |
| env | `emscripten_set_canvas_element_size` | function |
| env | `emscripten_get_device_pixel_ratio` | function |
| env | `is_mobile_browser` | function |
| env | `install_pointer_source_tracking` | function |
| env | `emscripten_set_mousedown_callback_on_thread` | function |
| env | `emscripten_set_mouseup_callback_on_thread` | function |
| env | `emscripten_set_mousemove_callback_on_thread` | function |
| env | `emscripten_set_keydown_callback_on_thread` | function |
| env | `emscripten_set_keyup_callback_on_thread` | function |
| env | `emscripten_set_touchstart_callback_on_thread` | function |
| env | `emscripten_set_touchend_callback_on_thread` | function |
| env | `emscripten_set_touchmove_callback_on_thread` | function |
| env | `emscripten_set_touchcancel_callback_on_thread` | function |
| env | `emscripten_set_wheel_callback_on_thread` | function |
| env | `emscripten_set_mouseleave_callback_on_thread` | function |
| env | `emscripten_set_mouseenter_callback_on_thread` | function |
| env | `emscripten_set_pointerlockerror_callback_on_thread` | function |
| env | `emscripten_set_blur_callback_on_thread` | function |
| env | `emscripten_set_focus_callback_on_thread` | function |
| env | `emscripten_get_visibility_status` | function |
| env | `emscripten_set_visibilitychange_callback_on_thread` | function |
| env | `is_touch_mobile` | function |
| env | `is_touch_screen_device` | function |
| env | `has_keyboard` | function |
| env | `has_mouse` | function |
| env | `emscripten_asm_const_int_sync_on_main_thread` | function |
| env | `js_web_client_take_webtransport_probe_result` | function |
| env | `js_web_client_page_visible` | function |
| env | `js_web_client_ms_since_navigation` | function |
| env | `js_web_client_wasm_cache_state` | function |
| env | `js_web_client_start_webtransport_probe` | function |
| env | `sync_text_and_pos` | function |
| env | `setup_font` | function |
| env | `blur_text_input` | function |
| env | `reset_current_text_input` | function |
| env | `update_text_box_rect` | function |
| env | `choose_current_text_input` | function |
| env | `set_text_box_horiz_alignment` | function |
| env | `set_text_box_vert_alignment` | function |
| env | `set_text_color` | function |
| env | `set_text_box_overlay` | function |
| env | `focus_text_input` | function |
| env | `copy_pending_text` | function |
| env | `shift_canvas` | function |
| env | `exit` | function |
| env | `glBindBuffer` | function |
| env | `glBufferSubData` | function |
| env | `glUnmapBuffer` | function |
| env | `glGenBuffers` | function |
| env | `glBufferData` | function |
| env | `glDeleteBuffers` | function |
| env | `glBindBufferBase` | function |
| env | `glViewport` | function |
| env | `glScissor` | function |
| env | `glColorMask` | function |
| env | `glDepthMask` | function |
| env | `glStencilMask` | function |
| env | `glClearBufferfv` | function |
| env | `glClearBufferfi` | function |
| env | `glClearBufferiv` | function |
| env | `glClearColor` | function |
| env | `glClearDepthf` | function |
| env | `glClearStencil` | function |
| env | `glClear` | function |
| env | `glUseProgram` | function |
| env | `glStencilFunc` | function |
| env | `glActiveTexture` | function |
| env | `glBindTexture` | function |
| env | `rbxTexSubImage2DWebCodecsFrame` | function |
| env | `glGenFramebuffers` | function |
| env | `glBindFramebuffer` | function |
| env | `glFramebufferTextureLayer` | function |
| env | `glCheckFramebufferStatus` | function |
| env | `glBlitFramebuffer` | function |
| env | `glDeleteFramebuffers` | function |
| env | `glInvalidateFramebuffer` | function |
| env | `glGenerateMipmap` | function |
| env | `glDrawBuffers` | function |
| env | `glDisable` | function |
| env | `glEnable` | function |
| env | `glCullFace` | function |
| env | `glPolygonOffset` | function |
| env | `glBlendFunc` | function |
| env | `glBlendFuncSeparate` | function |
| env | `glDepthFunc` | function |
| env | `glStencilOp` | function |
| env | `glCopyTexSubImage2D` | function |
| env | `glBindBufferRange` | function |
| env | `glGenVertexArrays` | function |
| env | `glBindVertexArray` | function |
| env | `glClientWaitSync` | function |
| env | `glDeleteSync` | function |
| env | `glFenceSync` | function |
| env | `glDeleteVertexArrays` | function |
| env | `glGetString` | function |
| env | `glGetError` | function |
| env | `glGetIntegerv` | function |
| env | `glDeleteShader` | function |
| env | `glDeleteProgram` | function |
| env | `glDeleteTextures` | function |
| env | `glDeleteRenderbuffers` | function |
| env | `glMapBufferRange` | function |
| env | `glGetProgramiv` | function |
| env | `rbxGetWebCodecsFrameSizeGL` | function |
| env | `glFramebufferRenderbuffer` | function |
| env | `glFramebufferTexture2D` | function |
| env | `glDisableVertexAttribArray` | function |
| env | `glEnableVertexAttribArray` | function |
| env | `glVertexAttribPointer` | function |
| env | `glDrawElements` | function |
| env | `glDrawArrays` | function |
| env | `glDrawElementsInstanced` | function |
| env | `glDrawArraysInstanced` | function |
| env | `glGetShaderiv` | function |
| env | `glCreateShader` | function |
| env | `glShaderSource` | function |
| env | `glCompileShader` | function |
| env | `glGetShaderInfoLog` | function |
| env | `glCreateProgram` | function |
| env | `glAttachShader` | function |
| env | `glBindAttribLocation` | function |
| env | `glLinkProgram` | function |
| env | `glGetProgramInfoLog` | function |
| env | `glGetUniformBlockIndex` | function |
| env | `glUniformBlockBinding` | function |
| env | `glGetActiveUniformBlockiv` | function |
| env | `glGetActiveUniform` | function |
| env | `glGetUniformLocation` | function |
| env | `glUniform1i` | function |
| env | `glGenRenderbuffers` | function |
| env | `glBindRenderbuffer` | function |
| env | `glRenderbufferStorageMultisample` | function |
| env | `glRenderbufferStorage` | function |
| env | `glPixelStorei` | function |
| env | `glCompressedTexSubImage3D` | function |
| env | `glCompressedTexImage2D` | function |
| env | `glCompressedTexSubImage2D` | function |
| env | `glTexSubImage3D` | function |
| env | `glTexSubImage2D` | function |
| env | `glTexParameterfv` | function |
| env | `glTexParameteri` | function |
| env | `glTexParameterf` | function |
| env | `glReadPixels` | function |
| env | `glGenTextures` | function |
| env | `glTexStorage3D` | function |
| env | `glTexStorage2D` | function |
| env | `glCompressedTexImage3D` | function |
| env | `glTexImage3D` | function |
| env | `glTexImage2D` | function |
| env | `applyPendingCanvasResize` | function |
| env | `emscripten_webgl_make_context_current` | function |
| env | `emscripten_webgl_create_context` | function |
| env | `emscripten_webgl_destroy_context` | function |
| env | `emscripten_webgl_get_context_attributes` | function |
| env | `emscripten_get_canvas_element_size` | function |
| env | `glClipControlEXT` | function |
| env | `wgpuQueueWriteBuffer` | function |
| env | `wgpuBufferGetSize` | function |
| env | `wgpuCommandEncoderCopyBufferToBuffer` | function |
| env | `wgpuCommandEncoderFinish` | function |
| env | `wgpuDeviceCreateTexture` | function |
| env | `wgpuDeviceCreateBindGroup` | function |
| env | `wgpuCommandEncoderCopyTextureToTexture` | function |
| env | `wgpuCommandEncoderBeginComputePass` | function |
| env | `wgpuCommandEncoderBeginRenderPass` | function |
| env | `wgpuRenderPassEncoderEnd` | function |
| env | `wgpuQueueWriteTexture` | function |
| env | `wgpuTextureCreateView` | function |
| env | `wgpuDeviceCreateBindGroupLayout` | function |
| env | `wgpuDeviceCreatePipelineLayout` | function |
| env | `wgpuDeviceCreateRenderPipeline` | function |
| env | `wgpuRenderPassEncoderSetPipeline` | function |
| env | `wgpuRenderPassEncoderSetBindGroup` | function |
| env | `wgpuRenderPassEncoderDraw` | function |
| env | `wgpuRenderPassEncoderPushDebugGroup` | function |
| env | `wgpuCommandEncoderPushDebugGroup` | function |
| env | `wgpuComputePassEncoderPushDebugGroup` | function |
| env | `wgpuRenderPassEncoderSetVertexBuffer` | function |
| env | `wgpuRenderPassEncoderSetIndexBuffer` | function |
| env | `wgpuRenderPassEncoderDrawIndexed` | function |
| env | `wgpuComputePassEncoderEnd` | function |
| env | `wgpuComputePassEncoderSetPipeline` | function |
| env | `wgpuComputePassEncoderDispatchWorkgroups` | function |
| env | `wgpuComputePassEncoderSetBindGroup` | function |
| env | `wgpuDeviceGetLimits` | function |
| env | `wgpuComputePassEncoderPopDebugGroup` | function |
| env | `wgpuRenderPassEncoderPopDebugGroup` | function |
| env | `wgpuRenderPassEncoderSetStencilReference` | function |
| env | `wgpuRenderPassEncoderSetViewport` | function |
| env | `wgpuRenderPassEncoderSetScissorRect` | function |
| env | `wgpuCommandEncoderPopDebugGroup` | function |
| env | `rbxCopyWebCodecsFrameToTexture` | function |
| env | `wgpuSurfaceConfigure` | function |
| env | `applyPendingBrowserCanvasResize` | function |
| env | `wgpuQueueSubmit` | function |
| env | `wgpuInstanceCreateSurface` | function |
| env | `presentBrowserFrame` | function |
| env | `wgpuDeviceCreateCommandEncoder` | function |
| env | `emscripten_webgpu_get_device` | function |
| env | `rbxGetWebCodecsFrameSizeWgpu` | function |
| env | `wgpuDeviceGetAdapterInfo` | function |
| env | `wgpuDeviceHasFeature` | function |
| env | `getWebGpuTimestampInterval` | function |
| env | `wgpuDeviceCreateQuerySet` | function |
| env | `wgpuCommandEncoderResolveQuerySet` | function |
| env | `wgpuDeviceCreateSampler` | function |
| env | `wgpuDeviceCreateComputePipeline` | function |
| env | `wgpuCommandEncoderCopyTextureToBuffer` | function |
| env | `wgpuTextureGetDepthOrArrayLayers` | function |
| env | `wgpuTextureGetDimension` | function |
| env | `wgpuTextureGetUsage` | function |
| env | `emwgpuDelete` | function |
| env | `emwgpuBufferGetConstMappedRange` | function |
| env | `emwgpuBufferMapAsync` | function |
| env | `emwgpuBufferUnmap` | function |
| env | `emwgpuDeviceDestroy` | function |
| env | `emwgpuShaderModuleGetCompilationInfo` | function |
| env | `emwgpuDeviceCreateBuffer` | function |
| env | `emwgpuDeviceCreateShaderModule` | function |
| env | `emwgpuGetPreferredFormat` | function |
| env | `rbx_wasm_rna_shutdown_stream_read_js` | function |
| env | `rbx_wasm_rna_close_js` | function |
| env | `rbx_wasm_rna_pause_stream_read_js` | function |
| env | `rbx_wasm_rna_shutdown_stream_write_js` | function |
| env | `rbx_wasm_rna_open_stream_js` | function |
| env | `rbx_wasm_rna_resume_stream_read_js` | function |
| env | `rbx_wasm_rna_send_datagram_js` | function |
| env | `rbx_wasm_rna_receive_ring_consumed_js` | function |
| env | `emscripten_async_call` | function |
| env | `rbx_wasm_rna_send_connection_close_js` | function |
| env | `rbx_wasm_rna_is_supported_js` | function |
| env | `rbx_wasm_rna_connect_js` | function |
| env | `rbx_wasm_rna_write_stream_js` | function |
| env | `emscripten_stack_snapshot` | function |
| env | `emscripten_stack_unwind_buffer` | function |
| env | `HaveOffsetConverter` | function |
| env | `emscripten_pc_get_function` | function |
| env | `rbxWebCodecsCloseFrame` | function |
| env | `rbxWebCodecsDestroy` | function |
| env | `rbxWebCodecsCreate` | function |
| env | `rbxWebCodecsBeginConfig` | function |
| env | `rbxWebCodecsCheckConfigSupport` | function |
| env | `rbxWebCodecsDecode` | function |
| env | `rbxWebCodecsSetVideoDecoderConfig` | function |
| env | `rbxWebCodecsTakeVideoFrame` | function |
| env | `rbxWebCodecsStatus` | function |
| env | `rbxWebCodecsFlush` | function |
| env | `rbxWebCodecsReset` | function |
| env | `js_request_keyboard_layout` | function |
| env | `js_keyboard_layout_status` | function |
| env | `js_copy_keyboard_layout_key` | function |
| env | `RBX_setFullWasmStackTrace` | function |
| env | `RBX_restoreWasmStackTraceLimit` | function |
| env | `read_host_info_int` | function |
| env | `read_host_info_string` | function |
| env | `get_hardware_concurrency` | function |
| env | `set_crash_attribute` | function |
| env | `report_crash` | function |
| env | `clear_crash_attribute` | function |
| env | `emscripten_runtime_keepalive_push` | function |
| env | `emscripten_websocket_new` | function |
| env | `emscripten_websocket_set_onopen_callback_on_thread` | function |
| env | `emscripten_websocket_set_onmessage_callback_on_thread` | function |
| env | `emscripten_websocket_set_onerror_callback_on_thread` | function |
| env | `emscripten_websocket_set_onclose_callback_on_thread` | function |
| env | `emscripten_websocket_close` | function |
| env | `emscripten_websocket_delete` | function |
| env | `emscripten_websocket_send_binary` | function |
| env | `emscripten_websocket_send_utf8_text` | function |
| env | `rbx_opfs_install_helpers` | function |
| env | `__asyncjs__rbx_opfs_clear` | function |
| env | `__asyncjs__rbx_opfs_file_size` | function |
| env | `__asyncjs__rbx_opfs_get_offset` | function |
| env | `rbx_opfs_free` | function |
| env | `__asyncjs__rbx_opfs_set` | function |
| env | `__asyncjs__rbx_opfs_list` | function |
| env | `__asyncjs__rbx_opfs_contains` | function |
| env | `rbx_opfs_close` | function |
| env | `__asyncjs__rbx_opfs_get` | function |
| env | `rbx_opfs_read_sync_if_cached` | function |
| env | `__asyncjs__rbx_opfs_get_buffer_offset` | function |
| env | `__asyncjs__rbx_opfs_remove` | function |
| env | `__asyncjs__rbx_opfs_category_list` | function |
| env | `__asyncjs__rbx_opfs_open` | function |
| env | `__asyncjs__rbx_opfs_get_buffer` | function |
| env | `__asyncjs__rbx_opfs_delete_old_cache` | function |
| env | `__asyncjs__rbx_opfs_list_sized` | function |
| env | `__asyncjs__rbx_opfs_remove_batch` | function |
| env | `__asyncjs__fiber_transfer_js` | function |
| env | `fiber_destroy_js` | function |
| env | `__asyncjs__create_suspended_fiber_js` | function |
| env | `emscripten_start_fetch` | function |
| env | `emscripten_fetch_free` | function |
| env | `_emscripten_fetch_get_response_headers_length` | function |
| env | `_emscripten_fetch_get_response_headers` | function |
| wasi_snapshot_preview1 | `proc_exit` | function |
| wasi_snapshot_preview1 | `environ_sizes_get` | function |
| wasi_snapshot_preview1 | `environ_get` | function |
| env | `_tzset_js` | function |
| env | `_abort_js` | function |
| wasi_snapshot_preview1 | `clock_time_get` | function |
| env | `emscripten_console_log` | function |
| env | `emscripten_console_warn` | function |
| env | `_emscripten_log_formatted` | function |
| env | `emscripten_date_now` | function |
| env | `_emscripten_thread_set_strongref` | function |
| env | `__syscall_getegid32` | function |
| wasi_snapshot_preview1 | `random_get` | function |
| env | `__syscall_geteuid32` | function |
| env | `__syscall_getgid32` | function |
| env | `__syscall_getuid32` | function |
| env | `_emscripten_init_main_thread_js` | function |
| env | `_emscripten_thread_mailbox_await` | function |
| env | `_mktime_js` | function |
| env | `_localtime_js` | function |
| env | `_gmtime_js` | function |
| env | `_msync_js` | function |
| wasi_snapshot_preview1 | `fd_pread` | function |
| env | `_emscripten_receive_on_main_thread_js` | function |
| env | `emscripten_check_blocking_allowed` | function |
| env | `__pthread_create_js` | function |
| env | `_emscripten_thread_cleanup` | function |
| env | `emscripten_unwind_to_js_event_loop` | function |
| env | `_emscripten_runtime_keepalive_clear` | function |
| env | `__call_sighandler` | function |
| env | `emscripten_num_logical_cores` | function |
| env | `emscripten_get_heap_max` | function |
| env | `_emscripten_notify_mailbox_postmessage` | function |
| env | `emscripten_resize_heap` | function |

## Exports (86)

| Name | Kind |
|---|---|
| `__wasm_call_ctors` | function |
| `__getTypeName` | function |
| `_embind_initialize_bindings` | function |
| `__indirect_function_table` | table |
| `pthread_self` | function |
| `malloc` | function |
| `free` | function |
| `rbx_fs_add_file` | function |
| `rbx_fs_preload_asset` | function |
| `realloc` | function |
| `rbx_fs_set_base_url` | function |
| `rbx_fs_load_index` | function |
| `rbx_fs_register_asset` | function |
| `rbxJspiJsAllocatorEnter` | function |
| `rbxJspiJsAllocatorLeave` | function |
| `linking_on_prompt_result` | function |
| `web_client_revoke_telemetry_storage` | function |
| `__main_argc_argv` | function |
| `main_loop_iteration` | function |
| `web_client_record_browser_event` | function |
| `on_virtual_text_changed` | function |
| `update_virtual_keyboard_bounds` | function |
| `on_return_pressed` | function |
| `webview_on_message` | function |
| `webview_on_close` | function |
| `htons` | function |
| `FMOD_JS_MixerSlowpathFunction` | function |
| `FMOD_JS_MixerFastpathFunction` | function |
| `FMOD_JS_MixFunction` | function |
| `wgpuDeviceAddRef` | function |
| `emwgpuCreateBindGroup` | function |
| `emwgpuCreateBindGroupLayout` | function |
| `emwgpuCreateCommandBuffer` | function |
| `emwgpuCreateCommandEncoder` | function |
| `emwgpuCreateComputePassEncoder` | function |
| `emwgpuCreateComputePipeline` | function |
| `emwgpuCreateExternalTexture` | function |
| `emwgpuCreatePipelineLayout` | function |
| `emwgpuCreateQuerySet` | function |
| `emwgpuCreateRenderBundle` | function |
| `emwgpuCreateRenderBundleEncoder` | function |
| `emwgpuCreateRenderPassEncoder` | function |
| `emwgpuCreateRenderPipeline` | function |
| `emwgpuCreateSampler` | function |
| `emwgpuCreateSurface` | function |
| `emwgpuCreateTexture` | function |
| `emwgpuCreateTextureView` | function |
| `emwgpuCreateAdapter` | function |
| `emwgpuImportBuffer` | function |
| `emwgpuCreateDevice` | function |
| `emwgpuCreateQueue` | function |
| `emwgpuCreateShaderModule` | function |
| `emwgpuOnCompilationInfoCompleted` | function |
| `emwgpuOnCreateComputePipelineCompleted` | function |
| `emwgpuOnCreateRenderPipelineCompleted` | function |
| `emwgpuOnDeviceLostCompleted` | function |
| `emwgpuOnMapAsyncCompleted` | function |
| `emwgpuOnPopErrorScopeCompleted` | function |
| `emwgpuOnRequestAdapterCompleted` | function |
| `emwgpuOnRequestDeviceCompleted` | function |
| `emwgpuOnWorkDoneCompleted` | function |
| `emwgpuOnUncapturedError` | function |
| `wasmCrashCallback` | function |
| `crash_reporter_prepare_js_report` | function |
| `get_stack_ptr` | function |
| `set_stack_ptr` | function |
| `get_stack_base` | function |
| `get_stack_end` | function |
| `set_stack_limits` | function |
| `emscripten_stack_set_limits` | function |
| `fiber_entry` | function |
| `_emscripten_tls_init` | function |
| `_emscripten_run_callback_on_thread` | function |
| `_emscripten_thread_init` | function |
| `__set_thread_state` | function |
| `_emscripten_thread_crashed` | function |
| `_emscripten_run_js_on_main_thread_done` | function |
| `_emscripten_run_js_on_main_thread` | function |
| `_emscripten_thread_free_data` | function |
| `_emscripten_thread_exit` | function |
| `_emscripten_check_mailbox` | function |
| `memalign` | function |
| `__trap` | function |
| `_emscripten_stack_restore` | function |
| `_emscripten_stack_alloc` | function |
| `emscripten_stack_get_current` | function |
