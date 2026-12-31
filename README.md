# LLM Fingerprint

LLM Fingerprint 帮你判断一个 AI 接口的回答最像哪款模型。它会让接口生成三组数字，与已知模型的回答进行比较，列出最相似的三个模型。

本项目由 AI 模型 `gpt-6.3-astra` 编写，初衷是通过开发一款 Windows 桌面应用，体验新的 [NSH 框架](https://github.com/longbridge/nsh)。

## 下载

适用于 Windows 11 64 位。前往 [GitHub Releases](https://github.com/Xanerix/llm-fingerprint/releases/latest) 下载：

- **桌面版** `llm-fingerprint.zip`：解压整个压缩包，双击 `llm-fingerprint.exe` 即可使用。
- **命令行版** `llmfp-windows-x64.zip`：解压后在 PowerShell 中运行 `llmfp.exe`。

想从源码运行？请看[开发指南](DEVELOPMENT.md#从源码运行)。

## 检测一个接口

1. 打开「在线检测」，按服务商提供的说明选择接口类型，填写接口地址（Base URL）、模型名和 API Key。
2. 第一次使用时，在「指纹库」里选择「允许联网」，程序会在检测时下载用于对比的数据。以后可以选「本机缓存」。
3. 核对页面显示的请求地址，点击「开始检测」。每次检测会向该地址发送 **3 次请求**，服务商可能收费。

API Key 只在本次使用时保留，不会保存到文件。

## 离线分析已有回答

如果你已经保存了模型的数字回答，按[样本格式](DEVELOPMENT.md#样本格式)整理成 JSON 文件，在「导入复算」中打开。文件里有多轮回答时，选好轮次再点「复算本轮」。已有本地指纹库就能离线完成，不需要 API Key。

## 怎么看结果？

排名第一的是指纹库里回答最相似的模型。比如第一名显示 `99.28%`，这个数字只考虑了库里已有的模型。如果实际使用的模型没被收录，它就不会出现在排名里。单次结果不能证明服务商更换了模型。

## 命令行

在 `llmfp.exe` 所在目录打开 PowerShell。首次使用且没有指纹库时，先运行 `.\llmfp.exe bank update`。

```powershell
.\llmfp.exe score .\report.json
.\llmfp.exe score .\report.json --round 1 --json
.\llmfp.exe --help
```

[命令行在线检测、配置和返回值](DEVELOPMENT.md#命令行接口)
