// 让 Vue 生成可交互的客户端 render 函数，宿主节点由用例提供。
export default {
    name:            'merge',
    viteEnvironment: 'client',
    setup:           () => ({ teardown() {} }),
}
