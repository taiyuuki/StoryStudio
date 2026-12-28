import { createApp } from 'vue'
import { createPinia } from 'pinia'
import piniaPluginPersistedstate from 'pinia-plugin-persistedstate'
import { ID_INJECTION_KEY } from 'element-plus'

import '@fortawesome/fontawesome-free/css/all.min.css'

// ElMessage / ElMessageBox 为代码直调（不经模板解析器），样式需手动引入
import 'element-plus/es/components/message/style/css'
import 'element-plus/es/components/message-box/style/css'
import '@/styles/common.scss'

import App from './App.vue'
import { router } from './router'
import { initFormAutoGrow } from './form-autogrow'

const app = createApp(App)
const pinia = createPinia()
pinia.use(piniaPluginPersistedstate)

// 组件按需引入、不装 ElementPlus 插件：ElPopover / ElDialog 生成弹层 id 用的注入 key
// 得手动给一份（与插件默认值一致），否则每个弹层挂载时都会在控制台告警
app.provide(ID_INJECTION_KEY, { prefix: 1024, current: 0 })
app.use(pinia)
app.use(router)
app.mount('#app')

initFormAutoGrow()
