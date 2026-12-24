import Foundation
import llama

// Standalone, bounded, text-only decoder. No desktop, network or tool access is required.
// The parent supplies only a short label and the completed utterance.
final class LocalPlan {
  private let model: OpaquePointer
  private let context: OpaquePointer
  private let vocab: OpaquePointer
  private static let backend: Void = {
    llama_log_set({ _, _, _ in }, nil)
    llama_backend_init()
  }()

  init?(_ file: String) {
    _ = Self.backend
    var options = llama_model_default_params()
    options.n_gpu_layers = 99
    guard let model = llama_model_load_from_file(file, options) else { return nil }
    var c = llama_context_default_params()
    c.n_ctx = 512
    c.n_batch = 512
    c.n_ubatch = 512
    c.n_threads = 3
    c.n_threads_batch = 3
    guard let vocab = llama_model_get_vocab(model), let context = llama_init_from_model(model, c)
    else {
      llama_model_free(model)
      return nil
    }
    self.model = model
    self.vocab = vocab
    self.context = context
  }

  deinit {
    llama_free(context)
    llama_model_free(model)
  }

  func predict(_ prompt: String) -> String? {
    var src = [llama_token](repeating: 0, count: 448)
    let len = llama_tokenize(vocab, prompt, Int32(prompt.utf8.count), &src, 448, false, true)
    guard len > 0, let batch = llama_batch_ext_init(context) else { return nil }
    defer { llama_batch_ext_free(batch) }
    guard let sampler = llama_sampler_init_greedy() else { return nil }
    defer {
      llama_sampler_free(sampler)
      llama_memory_clear(llama_get_memory(context), true)
    }
    var ids = Array(src.prefix(Int(len)))
    var result = [UInt8]()
    var piece = [CChar](repeating: 0, count: 192)
    var pos: Int32 = 0
    for _ in 0..<20 {
      llama_batch_ext_clear(batch)
      for (i, token) in ids.enumerated() {
        let j = llama_batch_ext_add_token(batch, 0, token)
        guard j >= 0, llama_batch_ext_set_pos(batch, j, &pos),
          llama_batch_ext_set_output_logits(batch, j, i == ids.count - 1)
        else { return nil }
        pos += 1
      }
      guard llama_process(context, LLAMA_PROCESS_TYPE_DECODE, batch) == 0 else { return nil }
      let next = llama_sampler_sample(sampler, context, -1)
      if llama_vocab_is_eog(vocab, next) { return String(bytes: result, encoding: .utf8) }
      let n = llama_token_to_piece(vocab, next, &piece, 192, 0, false)
      guard n > 0 else { return nil }
      result.append(contentsOf: piece.prefix(Int(n)).map { UInt8(bitPattern: $0) })
      ids = [next]
    }
    return nil
  }
}

// This process never applies an edit. Even a valid model answer is only
// a candidate. The control helper checks the live field and the host
// independently checks the user's literal before constructing a call.
func serve() {
  guard
    let url = Bundle.main.url(forResource: "field", withExtension: "gguf", subdirectory: "Speech"),
    let model = LocalPlan(url.path)
  else { return }
  let system =
    "当前只有一个已聚焦的输入框。输入为“字段名：用户指令”。如果用户明确要求替换该字段，只照抄用户说的新值。否定、提问、讨论、假设、目标不符、多步操作或不确定，输出 -。只输出新值或 -，不要解释。"
  func read(_ field: String, _ instruction: String) -> String? {
    guard !field.isEmpty, field.count <= 16, field.allSatisfy({ $0.isLetter || $0.isNumber }),
      instruction.utf8.count <= 256, !instruction.contains("<|")
    else { return nil }
    let prompt =
      "<|im_start|>system\n\(system)<|im_end|>\n<|im_start|>user\n\(field)：\(instruction)<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
    return model.predict(prompt)
  }
  _ = read("字段", "准备")
  print("ready")
  fflush(stdout)
  while let line = readLine() {
    guard line.utf8.count <= 1024,
      let request = try? JSONDecoder().decode([String].self, from: Data(line.utf8)),
      request.count == 2
    else { break }
    let answer = read(request[0], request[1]) ?? ""
    guard let data = try? JSONEncoder().encode(answer) else { break }
    print(String(decoding: data, as: UTF8.self))
    fflush(stdout)
  }
}

serve()
llama_backend_free()
