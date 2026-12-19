@echo off
rem Builds ZL Equalizer 2 at the commit of tools\reference-harness as a VST3 plugin. Installs nothing.
rem First: bash tools/reference-harness/build.sh target/reference
rem Then, from the repository root: tools\null-test\build-zl.bat
rem Needs Git, Ninja, LLVM and Visual Studio 2026 with C++ and CMake. Set VCVARS for another edition.
if not defined VCVARS set "VCVARS=C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat"
call "%VCVARS%" >nul || exit /b 1
set "PATH=%PATH%;C:\Program Files\LLVM\bin"
git -C target\reference\zleq submodule update --init --recursive --depth 1 || exit /b 1
rem SSE2 has no fused multiply-add, like our code, so that both round alike
cmake -S target\reference\zleq -B target\reference\zlbuild -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang-cl -DCMAKE_CXX_COMPILER=clang-cl -DZL_JUCE_COPY_PLUGIN=FALSE -DZL_JUCE_FORMATS=VST3 -DZL_HWY_STATIC_TARGET=SSE2 || exit /b 1
cmake --build target\reference\zlbuild --target ZLEqualizer_VST3
