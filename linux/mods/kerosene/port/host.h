// Kerosene as a native jaxe mod: what the files in jaxe/ share.
#pragma once
#include <cstddef>
#include <cstdint>
#include <string>

#include <jaxe_mod.h>  // jaxe's crates/jaxe-mod/include (build.sh is told where)

namespace kj {
const std::string& modDir();
void ownLogName(char* text);  // "ViceHook.log" in it, where Kerosene sends the player for details, becomes jaxe's kerosene.log                  // the mod's folder, no slash at the end
const jaxe_host_api_t* host();                // null until jaxe has called jaxe_mod_entry
void noteFault(uint32_t sig, uintptr_t at);   // a fault a guard caught: the log's first few

namespace overlay {
void beginTick();                             // script thread: a new frame's list
void publish();                               // script thread: what is drawn so far is what shows
void render(const jaxe_overlay_t* s);         // jaxe's compositing thread
}  // namespace overlay
namespace services {
void tick();                                  // script thread, every frame
}
namespace vise {                              // VISE in the same game (vise.cpp)
void room();                                  // from jaxe_mod_entry: its hook out of jaxe's way
void tick();                                  // script thread, every frame: its hook's work
void close();
}  // namespace vise
namespace vehicles {                          // handling, plates and siren traffic (vehicles.cpp)
void tick();                                  // script thread, every frame
void close();
}  // namespace vehicles
bool savesWarned();                           // savesWarn's last word
}  // namespace kj
