# 冰冷的她醒来之前

3 至 6 人身份牌局。打出、调和或质疑手牌，在监禁与调和结算后按优先顺决定胜利者。

![游戏封面](assets/cover.webp)

## 安装与联机

1. 从 [Releases](https://github.com/Idavollia-market/Idavollia-Before-She-Wakes/releases/latest) 下载以 before_she_wakes 开头的 .atp 附件。
2. 在支持引擎 API 2.0 的 Idavollia 客户端中打开「设置 → 插件」，导入文件并启用《冰冷的她醒来之前》。
3. 从游戏库创建 3 至 6 人房间。房主安装后即可建房，客机可免装参战。

## 从源码构建

安装 Rust 1.100.1 或更高版本和 atp 0.3.0。在仓库根目录运行以下 PowerShell 命令。

~~~powershell
rustup target add wasm32-unknown-unknown
cargo test --locked
cargo build --locked --target wasm32-unknown-unknown --release --target-dir target
Copy-Item -LiteralPath target/wasm32-unknown-unknown/release/atp_before_she_wakes.wasm -Destination plugin.wasm -Force
atp validate .
atp sim . --players 3 --games 10 --seed 1
atp sim . --players 6 --games 10 --seed 1
atp pack . -o dist
atp validate dist/before_she_wakes-0.3.0.atp
~~~

## 许可范围

本插件的原创代码按 [MIT 许可证](LICENSE) 开源。游戏名称、商标、美术素材和第三方组件的权利归各自权利人所有。随附的 SDK（.cargo/atp-sdk）及其他第三方代码保留各自的许可声明，不适用本仓库的 MIT 授权。
