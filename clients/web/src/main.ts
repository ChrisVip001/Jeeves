import { createApp } from "vue";
import WebControls from "./WebControls.vue";
import "./ui/style.css";
import "./ui/today.css";
import "./style.css";
import { boot } from "./workspace";

void boot(() => createApp(WebControls).mount("#web-controls"));
