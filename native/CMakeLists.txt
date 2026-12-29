# Native camera layer. Derived from OmniCam's packages/vcam-native (MIT, (c) 2026 Orest Zogju):
# the Node addon and Linux backend are gone, a C ABI for Rust (src/ffi.cc) is new.
cmake_minimum_required(VERSION 3.20)
set(CMAKE_SYSTEM_VERSION 10.0 CACHE STRING "") # the newest installed Windows 10+ SDK
project(replay_vcam LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

option(REPLAY_FILTER "Build the DirectShow filter DLL and its test tools" OFF)
set(REPLAY_VERSION "0.1.0" CACHE STRING "Version stamped on the filter DLL")

set(SOFTCAM_DIR "${CMAKE_CURRENT_SOURCE_DIR}/third_party/softcam/src")
set(LIBYUV_DIR  "${CMAKE_CURRENT_SOURCE_DIR}/third_party/libyuv")

# Static CRT everywhere: the filter is loaded into Zoom, Discord..., which may lack the VC++
# redistributable, and the Rust side links the static CRT too (.cargo/config.toml).
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")

add_compile_options(/utf-8)
add_compile_definitions(WIN32 _WINDOWS _CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)

include(cmake/patch_softcam.cmake)
add_library(softcam_core STATIC
  "${SOFTCAM_GEN_DIR}/SenderAPI.cpp" "${SOFTCAM_GEN_DIR}/FrameBuffer.cpp"
  "${SOFTCAM_DIR}/softcamcore/Misc.cpp" "${SOFTCAM_DIR}/softcamcore/Watchdog.cpp")
target_include_directories(softcam_core PUBLIC "${SOFTCAM_GEN_DIR}" "${SOFTCAM_DIR}" "${SOFTCAM_DIR}/softcamcore")
target_link_libraries(softcam_core PUBLIC winmm)

set(LIBYUV_DISABLE_JPEG ON CACHE BOOL "" FORCE)
set(UNIT_TEST OFF CACHE BOOL "" FORCE)
add_subdirectory("${LIBYUV_DIR}" EXCLUDE_FROM_ALL)
target_compile_options(yuv PRIVATE /w)

add_library(replay_native STATIC src/ffi.cc src/pipeline.cc src/win_softcam.cc)
target_include_directories(replay_native PUBLIC src "${LIBYUV_DIR}/include")
target_compile_definitions(replay_native PRIVATE NOMINMAX _WIN32_WINNT=0x0A00)
target_compile_options(replay_native PRIVATE /EHsc /W4)
target_link_libraries(replay_native PUBLIC softcam_core yuv advapi32)

if(REPLAY_FILTER)
  string(REPLACE "." "," REPLAY_VERSION_COMMAS "${REPLAY_VERSION}")
  configure_file(src/version.rc.in "${CMAKE_CURRENT_BINARY_DIR}/version.rc" @ONLY)
  file(GLOB BASECLASSES_SRC "${SOFTCAM_DIR}/baseclasses/*.cpp")
  add_library(softcam_baseclasses STATIC ${BASECLASSES_SRC})
  target_include_directories(softcam_baseclasses PUBLIC "${SOFTCAM_DIR}/baseclasses")
  target_compile_definitions(softcam_baseclasses PRIVATE _LIB)
  target_compile_options(softcam_baseclasses PRIVATE /w)

  add_library(replay_vcam SHARED src/filter.cpp src/filter.def
    "${SOFTCAM_GEN_DIR}/DShowSoftcam.cpp" "${CMAKE_CURRENT_BINARY_DIR}/version.rc")
  target_include_directories(replay_vcam PRIVATE "${SOFTCAM_DIR}")
  target_link_libraries(replay_vcam PRIVATE softcam_core softcam_baseclasses
    strmiids ole32 oleaut32 uuid advapi32 user32 gdi32 winmm)

  # Test tools, never shipped: one pushes a pattern, the other reads the camera like Zoom would.
  add_executable(vcam_push tools/vcam_push.cc)
  target_link_libraries(vcam_push PRIVATE replay_native)
  add_executable(vcam_read tools/vcam_read.cc)
  target_link_libraries(vcam_read PRIVATE strmiids ole32 oleaut32 uuid)
endif()
