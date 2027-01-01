# Review settings before Play

An amber triangle next to a setting means Jaxe has a suggestion. Hover over the triangle for the reason or open **Play → Review settings**. The number counts suggestions. A single suggestion can cover linked controls. For example, a frame cap can enable frame generation even when its own selector says Off.

![Expanded suggestions on a simulated 6 GB Intel Arc GPU](hardware-advice.png)

- **Apply** saves the changes shown on that line. **Apply all** saves all displayed changes. They take effect on the next launch. Save your setup first if you want to compare later.
- **Dismiss** hides these suggestions and their markers on this PC. Changing a flagged setting can bring them back. Dismissal stays out of saved setups and exports.
- You can always press **Play** with your own settings.

## How Jaxe decides

The launcher checks the detected adapter and launch preview. The same rules cover dedicated Intel, AMD and NVIDIA GPUs, including older hardware. They are conservative hints. Scene content and other applications affect how much memory is available.

| Selection | When you may see advice |
|---|---|
| Streaming memory | Below 10 GB of dedicated VRAM, a manual pool limit reaches at least 75% of capacity and exceeds the normal automatic floor. A limit allows resources to load up to that size. It does not allocate the whole pool at launch. If automatic management is off, the suggestion shows both changes. |
| Memory management | Off on a discrete GPU below 10 GB. Explicit memory policy overrides take priority. |
| Texture streaming | High when the active profile would choose Low, on a discrete GPU below 10 GB or a shared-memory GPU with up to 16 GB of system RAM. |
| Resolution | Explicit 4K output below 10 GB of dedicated VRAM. The suggestion offers 1080p. |
| Frame generation | A generator is requested below 8 GB of dedicated VRAM. Related choices, including the 30 game / 60 shown cap, appear on the same line. |
| TAA | Off conflicts with a frame generator that keeps TAA enabled. This check also works without a memory reading. |

An unknown, remote, software or shared adapter gets no dedicated-capacity warning. The launcher can still explain a settings conflict. These checks cover specific combinations. An empty panel does not guarantee that a scene will fit.

## Read the last session

The two views below use the same synthetic Play log. The second view shows the highest **recorded fraction** of the GPU budget. Usage and budget come from the same sample. Windows can change that budget during play.

| Previous display | With memory history |
|---|---|
| ![Previous session card with frame rate and freezes](hardware-advice-before.png) | ![Updated session card showing 4900 MiB used against a 4400 MiB budget](hardware-advice-history.png) |

Two over-budget readings 5 to 90 seconds apart with no intervening recovery trigger advice. One spike can fill the bar. It takes repeated readings to turn it amber. Samples can be sparse, especially when memory use stays below budget.

A regular Play log needs a matching settings record, a discrete memory profile, a first scene and usable memory samples. The bar stays hidden without that evidence. For live readings, use **F10 → HUD → VRAM and streaming history** and press **F1**.
