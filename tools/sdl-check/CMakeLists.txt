# SPDX-License-Identifier: GPL-3.0-or-later
# Builds sdl_check against a local SDL3 source tree (patched by build.py). Windows and Linux.
cmake_minimum_required(VERSION 3.20)
project(sdl_check C)

set(SDL_SOURCE_DIR "" CACHE PATH "SDL3 source tree")
set(SDL_SHARED ON CACHE BOOL "" FORCE)
set(SDL_STATIC OFF CACHE BOOL "" FORCE)
set(SDL_TESTS OFF CACHE BOOL "" FORCE)
set(SDL_EXAMPLES OFF CACHE BOOL "" FORCE)
if(UNIX)
  # Headless machines and CI: gamepads need no video or audio backends.
  foreach(opt X11 WAYLAND KMSDRM ALSA PULSEAUDIO PIPEWIRE JACK SNDIO)
    set(SDL_${opt} OFF CACHE BOOL "" FORCE)
  endforeach()
  set(SDL_UNIX_CONSOLE_BUILD ON CACHE BOOL "" FORCE)
endif()
add_subdirectory("${SDL_SOURCE_DIR}" sdl EXCLUDE_FROM_ALL)

add_executable(sdl_check sdl_check.c)
target_link_libraries(sdl_check PRIVATE SDL3::SDL3)
if(WIN32)
  add_custom_command(TARGET sdl_check POST_BUILD
    COMMAND ${CMAKE_COMMAND} -E copy_if_different $<TARGET_FILE:SDL3::SDL3> $<TARGET_FILE_DIR:sdl_check>)
endif()
